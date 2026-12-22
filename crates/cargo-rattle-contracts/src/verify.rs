use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rattle_ir::{
    BoundaryMap, ContractItem, ContractManifest, ContractStatus, ItemKind, ProofInfo, ProofStatus,
    build_boundary_map, fnv1a_hex, validate_schema_version,
};
use serde::{Deserialize, Serialize};

use crate::codegen::{
    CodegenOptions, GeneratedHarness, collect_invariant_types, detect_crate_name,
    generate_kani_harnesses_with_options, strip_owner_generics,
};
use crate::config::{MAX_JSON_BYTES, RattleConfig, Scope, read_to_string_bounded};
use crate::scanner::{Diagnostic, Severity, scan_workspace};

pub const PROOF_CACHE_SCHEMA_VERSION: u32 = 1;
const MAX_KANI_OUTPUT_BYTES: u64 = 16 * 1024 * 1024;
const KANI_INSTALL_HINT: &str =
    "install with `cargo install --locked kani-verifier && cargo kani setup`";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProofCache {
    pub schema_version: u32,
    #[serde(default)]
    pub entries: BTreeMap<String, ProofInfo>,
}

impl Default for ProofCache {
    fn default() -> Self {
        Self {
            schema_version: PROOF_CACHE_SCHEMA_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

impl ProofCache {
    /// Loads the proof cache, failing closed (returning an empty cache) if missing or corrupt.
    pub fn load_fail_closed(path: &Path) -> Self {
        if !path.is_file() {
            return Self::default();
        }
        let Ok(raw) = read_to_string_bounded(path, MAX_JSON_BYTES) else {
            return Self::default();
        };
        let Ok(cache) = serde_json::from_str::<Self>(&raw) else {
            return Self::default();
        };
        if validate_schema_version(
            cache.schema_version,
            PROOF_CACHE_SCHEMA_VERSION,
            "proof_cache",
        )
        .is_err()
        {
            return Self::default();
        }
        cache
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed serializing proof cache: {e}"))?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
        }
        std::fs::write(path, format!("{json}\n"))
            .map_err(|e| format!("failed writing proof cache {}: {e}", path.display()))
    }
}

#[derive(Debug, Clone)]
pub struct VerifyOptions {
    pub backend: String,
    pub harness_path: PathBuf,
    pub cache_path: PathBuf,
    pub manifest_out: Option<PathBuf>,
    pub unwind: Option<u32>,
    pub timeout_secs: u64,
    pub no_cache: bool,
    pub require_proved: bool,
    pub allow_bounded: bool,
    pub include_private: bool,
    pub arbitrary: bool,
    pub type_bindings: BTreeMap<String, String>,
    pub kani_bin: Option<PathBuf>,
}

pub struct VerifyOutput {
    pub manifest: ContractManifest,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn validate_harness_name(name: &str) -> Result<(), String> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!(
            "invalid harness name `{name}`: must be non-empty ASCII [A-Za-z0-9_]"
        ));
    }
    Ok(())
}

fn push_len_prefixed(buf: &mut String, val: &str) {
    use std::fmt::Write as _;
    let _ = write!(buf, "{}:{val}|", val.len());
}

fn push_slice(buf: &mut String, label: &str, items: &[String]) {
    use std::fmt::Write as _;
    let _ = write!(buf, "{label}={}[", items.len());
    for s in items {
        push_len_prefixed(buf, s);
    }
    buf.push(']');
}

pub struct CacheKeyParams<'a> {
    pub item: &'a ContractItem,
    pub items_by_id: &'a BTreeMap<&'a str, &'a ContractItem>,
    pub boundary: &'a BoundaryMap,
    pub ctor_item_id: Option<&'a str>,
    pub owner_invariants: &'a [String],
    pub backend: &'a str,
    pub backend_version: Option<&'a str>,
    pub arbitrary: bool,
    pub type_bindings: &'a BTreeMap<String, String>,
    pub unwind: Option<u32>,
    pub include_private: bool,
    pub invariant_checked: bool,
}

#[must_use]
pub fn compute_proof_cache_key(params: &CacheKeyParams<'_>) -> String {
    // 1) contract_hash: canonical id + signature + generics + requires + ensures + invariants
    let mut contract_buf = String::new();
    push_len_prefixed(&mut contract_buf, &params.item.id);
    push_len_prefixed(&mut contract_buf, &params.item.signature);
    push_slice(&mut contract_buf, "generics", &params.item.generics);
    push_slice(&mut contract_buf, "requires", &params.item.requires);
    push_slice(&mut contract_buf, "ensures", &params.item.ensures);
    push_slice(&mut contract_buf, "invariants", &params.item.invariants);
    push_slice(
        &mut contract_buf,
        "owner_invariants",
        params.owner_invariants,
    );
    let contract_hash = fnv1a_hex(&contract_buf);

    // 2) impl_hash: item.body_hash + transitive callee body_hashes (cycle-guarded) + ctor
    let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for edge in &params.boundary.edges {
        if edge.callee_resolved {
            adj.entry(edge.caller.as_str())
                .or_default()
                .push(edge.callee.as_str());
        }
    }

    let mut visited: BTreeSet<&str> = BTreeSet::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    visited.insert(params.item.id.as_str());
    queue.push_back(params.item.id.as_str());
    if let Some(ctor_id) = params.ctor_item_id
        && visited.insert(ctor_id)
    {
        queue.push_back(ctor_id);
    }

    let mut transitive_hashes: BTreeMap<&str, &str> = BTreeMap::new();
    while let Some(curr) = queue.pop_front() {
        if let Some(callees) = adj.get(curr) {
            for &callee_id in callees {
                if visited.insert(callee_id) {
                    queue.push_back(callee_id);
                }
                if callee_id != params.item.id
                    && let Some(callee_item) = params.items_by_id.get(callee_id)
                {
                    transitive_hashes.insert(callee_id, callee_item.body_hash.as_str());
                }
            }
        }
    }

    let mut impl_buf = String::new();
    push_len_prefixed(&mut impl_buf, &params.item.body_hash);
    if let Some(ctor_id) = params.ctor_item_id {
        push_len_prefixed(&mut impl_buf, ctor_id);
        if let Some(ctor_item) = params.items_by_id.get(ctor_id) {
            push_slice(&mut impl_buf, "ctor_req", &ctor_item.requires);
            push_len_prefixed(&mut impl_buf, &ctor_item.body_hash);
        }
    }
    for (callee_id, body_hash) in transitive_hashes {
        push_len_prefixed(&mut impl_buf, callee_id);
        push_len_prefixed(&mut impl_buf, body_hash);
    }
    let impl_hash = fnv1a_hex(&impl_buf);

    // 3) opts_hash: backend, backend_version, arbitrary, type_bindings, unwind, include_private, invariant_checked
    let mut opts_buf = String::new();
    push_len_prefixed(&mut opts_buf, params.backend);
    push_len_prefixed(&mut opts_buf, params.backend_version.unwrap_or("<unknown>"));
    opts_buf.push_str(if params.arbitrary { "arb=1|" } else { "arb=0|" });
    opts_buf.push_str(if params.include_private {
        "priv=1|"
    } else {
        "priv=0|"
    });
    opts_buf.push_str(if params.invariant_checked {
        "inv=1|"
    } else {
        "inv=0|"
    });
    match params.unwind {
        Some(u) => push_len_prefixed(&mut opts_buf, &u.to_string()),
        None => push_len_prefixed(&mut opts_buf, "none"),
    }
    for (k, v) in params.type_bindings {
        push_len_prefixed(&mut opts_buf, k);
        push_len_prefixed(&mut opts_buf, v);
    }
    let opts_hash = fnv1a_hex(&opts_buf);

    fnv1a_hex(&format!("{contract_hash}:{impl_hash}:{opts_hash}"))
}

fn has_word(line: &str, word: &str) -> bool {
    let bytes = line.as_bytes();
    let wbytes = word.as_bytes();
    if wbytes.is_empty() || bytes.len() < wbytes.len() {
        return false;
    }
    let mut idx = 0usize;
    while let Some(rel) = line[idx..].find(word) {
        let start = idx + rel;
        let end = start + wbytes.len();
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        idx = start + 1;
    }
    false
}

#[must_use]
pub fn parse_kani_output(
    stdout: &str,
    stderr: &str,
    exit_ok: bool,
    unwind: Option<u32>,
    invariant_checked: bool,
    had_struct_invariant: bool,
) -> (ProofStatus, Option<String>) {
    let mut has_failure = false;
    let mut unwinding_failure = false;
    let mut rattle_unreachable = false;
    let mut cover_satisfied = false;
    let mut cover_unsatisfiable = false;
    let mut has_undetermined = false;
    let mut verification_failed = false;
    let mut verification_successful = false;
    let mut current_block = String::new();

    let flush_block = |block: &str,
                       has_failure: &mut bool,
                       unwinding_failure: &mut bool,
                       rattle_unreachable: &mut bool,
                       cover_satisfied: &mut bool,
                       cover_unsatisfiable: &mut bool,
                       has_undetermined: &mut bool| {
        if block.is_empty() {
            return;
        }
        let lower = block.to_ascii_lowercase();
        let is_unwinding = lower.contains("unwinding") || lower.contains(".unwind.");
        let is_rattle_check = lower.contains("rattle");
        let is_cover_check = block.contains("rattle_post_reachable");

        if is_cover_check {
            if has_word(block, "SATISFIED") {
                *cover_satisfied = true;
            }
            if has_word(block, "UNSATISFIABLE") || has_word(block, "UNREACHABLE") {
                *cover_unsatisfiable = true;
            }
        }

        if has_word(block, "UNREACHABLE") && is_rattle_check {
            *rattle_unreachable = true;
        }

        if has_word(block, "FAILURE") {
            if is_unwinding {
                *unwinding_failure = true;
            } else {
                *has_failure = true;
            }
        }

        if has_word(block, "UNDETERMINED") {
            *has_undetermined = true;
        }
    };

    for raw_line in stdout.lines().chain(stderr.lines()) {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("SUMMARY:") || line.starts_with("VERIFICATION:-") {
            flush_block(
                &current_block,
                &mut has_failure,
                &mut unwinding_failure,
                &mut rattle_unreachable,
                &mut cover_satisfied,
                &mut cover_unsatisfiable,
                &mut has_undetermined,
            );
            current_block.clear();
            if line.contains("VERIFICATION:- FAILED") {
                verification_failed = true;
            } else if line.contains("VERIFICATION:- SUCCESSFUL") {
                verification_successful = true;
            }
            continue;
        }

        if line.starts_with("Check ") {
            flush_block(
                &current_block,
                &mut has_failure,
                &mut unwinding_failure,
                &mut rattle_unreachable,
                &mut cover_satisfied,
                &mut cover_unsatisfiable,
                &mut has_undetermined,
            );
            current_block.clear();
        }

        if line.contains("VERIFICATION:- FAILED") {
            verification_failed = true;
        }
        if line.contains("VERIFICATION:- SUCCESSFUL") {
            verification_successful = true;
        }

        if !current_block.is_empty() {
            current_block.push('\n');
        }
        current_block.push_str(line);
    }
    flush_block(
        &current_block,
        &mut has_failure,
        &mut unwinding_failure,
        &mut rattle_unreachable,
        &mut cover_satisfied,
        &mut cover_unsatisfiable,
        &mut has_undetermined,
    );

    if has_failure
        || (verification_failed
            && !unwinding_failure
            && !has_undetermined
            && !rattle_unreachable
            && !cover_unsatisfiable)
    {
        return (
            ProofStatus::Counterexample,
            Some("Kani reported assertion failure / counterexample".to_owned()),
        );
    }

    if rattle_unreachable || cover_unsatisfiable {
        return (
            ProofStatus::Vacuous,
            Some("vacuous proof: `rattle_post_reachable` unreachable or unsatisfiable".to_owned()),
        );
    }

    if unwinding_failure || has_undetermined {
        return (
            ProofStatus::Inconclusive,
            Some("Kani proof inconclusive (UNDETERMINED or unwinding bound exceeded)".to_owned()),
        );
    }

    if exit_ok && verification_successful && cover_satisfied {
        if had_struct_invariant && !invariant_checked {
            return (
                ProofStatus::Skipped,
                Some("struct invariant omitted (no rattle-contracts dep)".to_owned()),
            );
        }
        if let Some(u) = unwind {
            return (
                ProofStatus::BoundedProved,
                Some(format!("bounded proof succeeded (unwind={u})")),
            );
        }
        return (ProofStatus::Proved, None);
    }

    let detail = if !exit_ok {
        "Kani exited with non-zero status without clean proof summary".to_owned()
    } else if !verification_successful {
        "missing `VERIFICATION:- SUCCESSFUL` in Kani output".to_owned()
    } else {
        "missing `rattle_post_reachable` SATISFIED cover check in Kani output".to_owned()
    };
    (ProofStatus::Inconclusive, Some(detail))
}

fn build_kani_command(kani_bin: Option<&Path>) -> Command {
    match kani_bin {
        Some(bin) => Command::new(bin),
        None => {
            let mut cmd = Command::new("cargo");
            cmd.arg("kani");
            cmd
        }
    }
}

fn probe_kani_version(root: &Path, kani_bin: Option<&Path>) -> Result<String, String> {
    let mut cmd = build_kani_command(kani_bin);
    cmd.arg("--version").current_dir(root);
    let label = kani_bin.map_or_else(
        || "`cargo kani`".to_owned(),
        |p| format!("`{}`", p.display()),
    );
    let out = cmd
        .output()
        .map_err(|e| format!("{label} is unavailable ({e}); {KANI_INSTALL_HINT}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.trim();
        if detail.is_empty() {
            return Err(format!("{label} --version failed; {KANI_INSTALL_HINT}"));
        }
        return Err(format!(
            "{label} --version failed ({detail}); {KANI_INSTALL_HINT}"
        ));
    }
    let version = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or("kani")
        .trim()
        .to_owned();
    Ok(if version.is_empty() {
        "kani".to_owned()
    } else {
        version
    })
}

fn read_bounded_pipe<R: Read>(mut reader: R) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = reader
        .by_ref()
        .take(MAX_KANI_OUTPUT_BYTES)
        .read_to_end(&mut buf);
    buf
}

fn run_kani_harness_with_timeout(
    root: &Path,
    kani_bin: Option<&Path>,
    harness_name: &str,
    timeout_secs: u64,
) -> Result<(String, String, bool, bool), String> {
    let mut cmd = build_kani_command(kani_bin);
    cmd.args(["--tests", "--harness", harness_name])
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed spawning Kani for harness `{harness_name}`: {e}"))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle =
        std::thread::spawn(move || stdout_pipe.map_or_else(Vec::new, read_bounded_pipe));
    let stderr_handle =
        std::thread::spawn(move || stderr_pipe.map_or_else(Vec::new, read_bounded_pipe));

    let start = Instant::now();
    let limit = Duration::from_secs(timeout_secs);
    let mut timed_out = false;
    let exit_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if start.elapsed() >= limit {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "failed waiting on Kani for harness `{harness_name}`: {e}"
                ));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();
    Ok((stdout, stderr, exit_ok, timed_out))
}

pub fn run_kani_verify(
    root: &Path,
    cfg: &RattleConfig,
    opts: &VerifyOptions,
) -> Result<VerifyOutput, String> {
    if opts.backend != "kani" {
        return Err(format!(
            "unsupported verify backend `{}` (supported: `kani`)",
            opts.backend
        ));
    }

    let backend_version = probe_kani_version(root, opts.kani_bin.as_deref())?;

    let scope = if opts.include_private {
        Some(Scope::All)
    } else {
        None
    };
    let mut scan = scan_workspace(root, cfg, scope, None)?;
    if scan.manifest.workspace_root == "." {
        scan.manifest.workspace_root = root.to_string_lossy().into_owned();
    }

    let crate_name = detect_crate_name(root);
    let codegen_opts = CodegenOptions {
        arbitrary: opts.arbitrary,
        type_bindings: opts.type_bindings.clone(),
        unwind: opts.unwind,
    };
    let suite = generate_kani_harnesses_with_options(
        &scan.manifest,
        &crate_name,
        opts.include_private,
        &codegen_opts,
    )?;

    if let Some(parent) = opts.harness_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
    }
    std::fs::write(&opts.harness_path, &suite.code)
        .map_err(|e| format!("failed writing {}: {e}", opts.harness_path.display()))?;

    let boundary = build_boundary_map(&scan.manifest);
    let invariant_types = collect_invariant_types(&scan.manifest);
    let mut owner_invariants_by_type: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for item in &scan.manifest.items {
        if matches!(item.kind, ItemKind::Struct | ItemKind::Enum) && !item.invariants.is_empty() {
            owner_invariants_by_type
                .insert(strip_owner_generics(&item.id), item.invariants.clone());
        }
    }

    let mut cache = if opts.no_cache {
        ProofCache::default()
    } else {
        ProofCache::load_fail_closed(&opts.cache_path)
    };

    let harnesses_by_id: BTreeMap<&str, &GeneratedHarness> = suite
        .harnesses
        .iter()
        .map(|h| (h.item_id.as_str(), h))
        .collect();

    let snapshot_items = scan.manifest.items.clone();
    let items_by_id: BTreeMap<&str, &ContractItem> =
        snapshot_items.iter().map(|i| (i.id.as_str(), i)).collect();

    let mut updated_items = scan.manifest.items;
    let mut diagnostics = Vec::new();

    for item in &mut updated_items {
        let Some(gen_entry) = harnesses_by_id.get(item.id.as_str()).copied() else {
            continue;
        };

        if let Some(reason) = &gen_entry.skip_reason {
            item.proof = ProofInfo {
                status: ProofStatus::Skipped,
                backend: Some(opts.backend.clone()),
                backend_version: Some(backend_version.clone()),
                harness: None,
                unwind: opts.unwind,
                cache_key: None,
                detail: Some(reason.clone()),
            };
        } else if let Some(harness_name) = &gen_entry.harness_name {
            validate_harness_name(harness_name)?;

            let self_ref = item.inputs.iter().any(|p| p.is_self && p.is_ref);
            let owner_key = item
                .id
                .rsplit_once("::")
                .map(|(owner, _)| strip_owner_generics(owner));
            let owner_invariants = owner_key
                .as_deref()
                .and_then(|k| owner_invariants_by_type.get(k))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let had_struct_invariant = self_ref
                && owner_key
                    .as_deref()
                    .is_some_and(|k| invariant_types.contains(k));

            let cache_key = compute_proof_cache_key(&CacheKeyParams {
                item,
                items_by_id: &items_by_id,
                boundary: &boundary,
                ctor_item_id: gen_entry.ctor_item_id.as_deref(),
                owner_invariants,
                backend: &opts.backend,
                backend_version: Some(&backend_version),
                arbitrary: opts.arbitrary,
                type_bindings: &opts.type_bindings,
                unwind: opts.unwind,
                include_private: opts.include_private,
                invariant_checked: gen_entry.invariant_checked,
            });

            if !opts.no_cache
                && let Some(cached) = cache.entries.get(&item.id)
                && matches!(
                    cached.status,
                    ProofStatus::Proved | ProofStatus::BoundedProved
                )
                && cached.cache_key.as_deref() == Some(cache_key.as_str())
            {
                item.proof = cached.clone();
            } else {
                let (stdout, stderr, exit_ok, timed_out) = run_kani_harness_with_timeout(
                    root,
                    opts.kani_bin.as_deref(),
                    harness_name,
                    opts.timeout_secs,
                )?;
                let (status, detail) = if timed_out {
                    (
                        ProofStatus::Inconclusive,
                        Some(format!(
                            "Kani timed out after {}s for harness `{harness_name}`",
                            opts.timeout_secs
                        )),
                    )
                } else {
                    parse_kani_output(
                        &stdout,
                        &stderr,
                        exit_ok,
                        opts.unwind,
                        gen_entry.invariant_checked,
                        had_struct_invariant,
                    )
                };
                item.proof = ProofInfo {
                    status,
                    backend: Some(opts.backend.clone()),
                    backend_version: Some(backend_version.clone()),
                    harness: Some(harness_name.clone()),
                    unwind: opts.unwind,
                    cache_key: Some(cache_key),
                    detail,
                };
                cache.entries.insert(item.id.clone(), item.proof.clone());
            }
        }

        match item.proof.status {
            ProofStatus::Counterexample => {
                diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "proof_counterexample".to_owned(),
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    message: item
                        .proof
                        .detail
                        .clone()
                        .unwrap_or_else(|| format!("Kani found counterexample for `{}`", item.id)),
                    baseline_eligible: false,
                });
            }
            ProofStatus::Vacuous => {
                diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "proof_vacuous".to_owned(),
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    message: item
                        .proof
                        .detail
                        .clone()
                        .unwrap_or_else(|| format!("vacuous proof detected for `{}`", item.id)),
                    baseline_eligible: false,
                });
            }
            ProofStatus::Inconclusive => {
                diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "proof_inconclusive".to_owned(),
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    message: item
                        .proof
                        .detail
                        .clone()
                        .unwrap_or_else(|| format!("inconclusive proof for `{}`", item.id)),
                    baseline_eligible: false,
                });
            }
            _ => {}
        }
    }

    if opts.require_proved {
        for item in &updated_items {
            if item.status != ContractStatus::Contracted
                || !matches!(item.kind, ItemKind::Fn | ItemKind::Method)
            {
                continue;
            }
            if matches!(
                item.proof.status,
                ProofStatus::Counterexample | ProofStatus::Vacuous | ProofStatus::Inconclusive
            ) {
                continue;
            }
            let ok = item.proof.status == ProofStatus::Proved
                || (opts.allow_bounded && item.proof.status == ProofStatus::BoundedProved);
            if !ok {
                diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "proof_required".to_owned(),
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    message: format!(
                        "contracted item `{}` has proof status `{}` (expected `proved`{})",
                        item.id,
                        item.proof.status.as_str(),
                        if opts.allow_bounded {
                            " or `bounded_proved`"
                        } else {
                            ""
                        }
                    ),
                    baseline_eligible: false,
                });
            }
        }
    }

    let final_manifest = ContractManifest::new(
        scan.manifest.workspace_root,
        updated_items,
        scan.manifest.summary.tautology_warnings,
        scan.manifest.summary.opaque_violations,
    );

    if !opts.no_cache {
        cache.save(&opts.cache_path)?;
    }
    if let Some(m_path) = &opts.manifest_out {
        crate::write_manifest(&final_manifest, m_path)?;
    }

    Ok(VerifyOutput {
        manifest: final_manifest,
        diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattle_ir::Visibility;

    fn mk_item(id: &str, body_hash: &str, calls: Vec<&str>) -> ContractItem {
        ContractItem {
            id: id.to_owned(),
            kind: ItemKind::Fn,
            visibility: Visibility::Pub,
            file: "src/lib.rs".to_owned(),
            line: 1,
            signature: format!("pub fn {id}()"),
            generics: Vec::new(),
            status: ContractStatus::Contracted,
            opaque: false,
            inputs: Vec::new(),
            output_ty: "u32".to_owned(),
            calls: calls.into_iter().map(str::to_owned).collect(),
            unconstrained_inputs: Vec::new(),
            constrains_output: true,
            exit_points: 1,
            requires: vec!["true".to_owned()],
            ensures: vec!["ret > 0".to_owned()],
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: body_hash.to_owned(),
            proof: ProofInfo::default(),
        }
    }

    #[test]
    fn validates_harness_names_strictly() {
        assert!(validate_harness_name("verify_src_lib_add").is_ok());
        assert!(validate_harness_name("h_123").is_ok());
        assert!(validate_harness_name("").is_err());
        assert!(validate_harness_name("bad-name").is_err());
        assert!(validate_harness_name("bad;rm -rf /").is_err());
        assert!(validate_harness_name("bad name").is_err());
    }

    #[test]
    fn parses_kani_outputs_strictly() {
        let ok_out = "\
Check 1: verify_add.assertion.1 - rattle ensures failed\n\
\t - Status: SUCCESS\n\
Check 2: verify_add.cover.1 - rattle_post_reachable\n\
\t - Status: SATISFIED\n\
VERIFICATION:- SUCCESSFUL\n";
        assert_eq!(
            parse_kani_output(ok_out, "", true, None, false, false).0,
            ProofStatus::Proved
        );
        assert_eq!(
            parse_kani_output(ok_out, "", true, Some(4), false, false).0,
            ProofStatus::BoundedProved
        );
        assert_eq!(
            parse_kani_output(ok_out, "", true, None, false, true),
            (
                ProofStatus::Skipped,
                Some("struct invariant omitted (no rattle-contracts dep)".to_owned())
            )
        );

        let vacuous_cover = "\
Check 1: rattle ensures failed\n\
\t - Status: UNREACHABLE\n\
Check 2: rattle_post_reachable\n\
\t - Status: UNSATISFIABLE\n\
VERIFICATION:- SUCCESSFUL\n";
        assert_eq!(
            parse_kani_output(vacuous_cover, "", true, None, false, false).0,
            ProofStatus::Vacuous
        );

        let cex = "\
Check 1: rattle ensures failed\n\
\t - Status: FAILURE\n\
VERIFICATION:- FAILED\n";
        assert_eq!(
            parse_kani_output(cex, "", false, None, false, false).0,
            ProofStatus::Counterexample
        );

        let missing_cover = "VERIFICATION:- SUCCESSFUL\n";
        assert_eq!(
            parse_kani_output(missing_cover, "", true, None, false, false).0,
            ProofStatus::Inconclusive
        );

        let undet = "\
Check 1: loop\n\
\t - Status: UNDETERMINED\n\
VERIFICATION:- INCONCLUSIVE\n";
        assert_eq!(
            parse_kani_output(undet, "", false, None, false, false).0,
            ProofStatus::Inconclusive
        );

        // Real Kani format puts `- Status:` BEFORE `- Description:` and emits passing unwinding assertions.
        let real_kani_ok = "\
Check 1: foo.unwind.1\n\
\t - Status: SUCCESS\n\
\t - Description: \"unwinding assertion loop 0\"\n\
Check 2: verify_src_lib_account_deposit.cover.1\n\
\t - Status: SATISFIED\n\
\t - Description: \"rattle_post_reachable\"\n\
\t - Location: tests/rattle_kani.rs:14:9 in function verify_src_lib_account_deposit\n\
VERIFICATION:- SUCCESSFUL\n";
        assert_eq!(
            parse_kani_output(real_kani_ok, "", true, None, true, true).0,
            ProofStatus::Proved
        );

        let real_kani_unwind_fail = "\
Check 1: foo.unwind.1\n\
\t - Status: FAILURE\n\
\t - Description: \"unwinding assertion loop 0\"\n\
Check 2: verify_foo.cover.1\n\
\t - Status: SATISFIED\n\
\t - Description: \"rattle_post_reachable\"\n\
VERIFICATION:- FAILED\n";
        assert_eq!(
            parse_kani_output(real_kani_unwind_fail, "", false, Some(2), false, false).0,
            ProofStatus::Inconclusive
        );
    }

    #[test]
    fn cache_key_tracks_transitive_callees_and_handles_cycles() {
        let a = mk_item("src::lib::a", "hash_a", vec!["src::lib::b"]);
        let b = mk_item("src::lib::b", "hash_b_1", vec!["src::lib::a"]);
        let manifest1 = ContractManifest::new(".", vec![a.clone(), b], 0, 0);
        let boundary1 = build_boundary_map(&manifest1);
        let map1: BTreeMap<&str, &ContractItem> =
            manifest1.items.iter().map(|i| (i.id.as_str(), i)).collect();
        let bindings = BTreeMap::new();

        let k1 = compute_proof_cache_key(&CacheKeyParams {
            item: &manifest1.items[0],
            items_by_id: &map1,
            boundary: &boundary1,
            ctor_item_id: None,
            owner_invariants: &[],
            backend: "kani",
            backend_version: Some("0.58.0"),
            arbitrary: false,
            type_bindings: &bindings,
            unwind: None,
            include_private: false,
            invariant_checked: false,
        });

        let b_changed = mk_item("src::lib::b", "hash_b_2", vec!["src::lib::a"]);
        let manifest2 = ContractManifest::new(".", vec![a, b_changed], 0, 0);
        let boundary2 = build_boundary_map(&manifest2);
        let map2: BTreeMap<&str, &ContractItem> =
            manifest2.items.iter().map(|i| (i.id.as_str(), i)).collect();

        let k2 = compute_proof_cache_key(&CacheKeyParams {
            item: &manifest2.items[0],
            items_by_id: &map2,
            boundary: &boundary2,
            ctor_item_id: None,
            owner_invariants: &[],
            backend: "kani",
            backend_version: Some("0.58.0"),
            arbitrary: false,
            type_bindings: &bindings,
            unwind: None,
            include_private: false,
            invariant_checked: false,
        });
        assert_ne!(k1, k2);
    }

    #[test]
    fn corrupt_proof_cache_fails_closed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("cache.json");
        std::fs::write(&p, "{corrupt json").expect("write");
        assert!(ProofCache::load_fail_closed(&p).entries.is_empty());

        std::fs::write(&p, r#"{"schema_version":99,"entries":{}}"#).expect("write");
        assert!(ProofCache::load_fail_closed(&p).entries.is_empty());
    }
}

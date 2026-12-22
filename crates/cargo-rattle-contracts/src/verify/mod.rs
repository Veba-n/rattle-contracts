pub mod creusot;
pub mod flux;
pub mod kani;
pub mod verus;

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
    GeneratedHarness, GeneratedSuite, collect_invariant_types, strip_owner_generics,
};
use crate::config::{
    MAX_JSON_BYTES, MAX_SOURCE_BYTES, RattleConfig, Scope, read_to_string_bounded,
};
use crate::scanner::{Diagnostic, Severity, scan_workspace};

pub use creusot::CreusotBackend;
pub use flux::FluxBackend;
pub use kani::KaniBackend;
pub use verus::VerusBackend;

pub const PROOF_CACHE_SCHEMA_VERSION: u32 = 1;
const MAX_VERIFIER_OUTPUT_BYTES: u64 = 16 * 1024 * 1024;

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
    pub verifier_bin: Option<PathBuf>,
}

impl VerifyOptions {
    #[must_use]
    pub fn resolved_verifier_bin(&self) -> Option<&Path> {
        self.verifier_bin.as_deref().or(self.kani_bin.as_deref())
    }
}

pub struct VerifyOutput {
    pub manifest: ContractManifest,
    pub diagnostics: Vec<Diagnostic>,
}

pub type BatchResults = BTreeMap<String, (ProofStatus, Option<String>)>;

pub trait VerifierBackend {
    fn name(&self) -> &'static str;

    fn probe_version(&self, root: &Path, bin_override: Option<&Path>) -> Result<String, String>;

    fn prepare(
        &self,
        root: &Path,
        manifest: &ContractManifest,
        opts: &VerifyOptions,
    ) -> Result<GeneratedSuite, String>;

    fn verify_item(
        &self,
        root: &Path,
        harness: &GeneratedHarness,
        version: &str,
        opts: &VerifyOptions,
    ) -> (ProofStatus, Option<String>);

    /// Optional batch execution hook for whole-crate/whole-file verifiers (Creusot, Flux, Verus).
    /// Returns `Some(Ok(map))` mapping `item_id -> (ProofStatus, Option<String>)`, or `None` to
    /// fall back to per-item `verify_item`.
    fn run_batch(
        &self,
        _root: &Path,
        _manifest: &ContractManifest,
        _suite: &GeneratedSuite,
        _version: &str,
        _opts: &VerifyOptions,
    ) -> Option<Result<BatchResults, String>> {
        None
    }
}

pub fn validate_harness_name(name: &str) -> Result<(), String> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!(
            "invalid harness name `{name}`: must be non-empty ASCII [A-Za-z0-9_]"
        ));
    }
    Ok(())
}

pub(crate) fn sanitize_item_harness_name(item_id: &str) -> String {
    let mut out = String::from("verify_");
    for ch in item_id.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    out
}

pub(crate) fn write_harness_file(path: &Path, code: &str) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
    }
    std::fs::write(path, code).map_err(|e| format!("failed writing {}: {e}", path.display()))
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

pub(crate) fn has_word(line: &str, word: &str) -> bool {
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

pub(crate) fn read_bounded_pipe<R: Read>(mut reader: R) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = reader
        .by_ref()
        .take(MAX_VERIFIER_OUTPUT_BYTES)
        .read_to_end(&mut buf);
    buf
}

pub(crate) fn probe_command_version(
    mut cmd: Command,
    root: &Path,
    label: &str,
    default_name: &str,
    install_hint: &str,
) -> Result<String, String> {
    cmd.arg("--version").current_dir(root);
    let out = cmd
        .output()
        .map_err(|e| format!("{label} is unavailable ({e}); {install_hint}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.trim();
        if detail.is_empty() {
            return Err(format!("{label} --version failed; {install_hint}"));
        }
        return Err(format!(
            "{label} --version failed ({detail}); {install_hint}"
        ));
    }
    let version = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or(default_name)
        .trim()
        .to_owned();
    Ok(if version.is_empty() {
        default_name.to_owned()
    } else {
        version
    })
}

pub(crate) fn run_command_with_timeout(
    mut cmd: Command,
    root: &Path,
    label: &str,
    timeout_secs: u64,
) -> Result<(String, String, bool, bool), String> {
    cmd.current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed spawning {label}: {e}"))?;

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
                return Err(format!("failed waiting on {label}: {e}"));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();
    Ok((stdout, stderr, exit_ok, timed_out))
}

/// Strips `//`, `/* ... */` comments (including nested block comments) and string/char literals
/// while preserving Rust lifetimes like `'a` and `'static`.
fn strip_comments_and_literals(source: &str) -> String {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        // Line comment: // ... \n
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }

        // Block comment: /* ... */ (supports nesting)
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(' ');
            continue;
        }

        // Raw string literal: r"...", r#"..."#, br"...", br#"..."#
        let raw_start = if bytes[i] == b'r'
            && (i == 0 || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_'))
        {
            Some(i + 1)
        } else if i + 1 < len
            && bytes[i] == b'b'
            && bytes[i + 1] == b'r'
            && (i == 0 || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_'))
        {
            Some(i + 2)
        } else {
            None
        };
        if let Some(mut j) = raw_start {
            let mut hashes = 0usize;
            while j < len && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < len && bytes[j] == b'"' {
                j += 1;
                while j < len {
                    if bytes[j] == b'"' {
                        let mut matched = 0usize;
                        while matched < hashes
                            && j + 1 + matched < len
                            && bytes[j + 1 + matched] == b'#'
                        {
                            matched += 1;
                        }
                        if matched == hashes {
                            j += 1 + hashes;
                            break;
                        }
                    }
                    j += 1;
                }
                out.push_str(" \"\" ");
                i = j;
                continue;
            }
        }

        // Normal or byte string literal: "..." or b"..."
        if bytes[i] == b'"' || (i + 1 < len && bytes[i] == b'b' && bytes[i + 1] == b'"') {
            if bytes[i] == b'b' {
                i += 1;
            }
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(" \"\" ");
            continue;
        }

        // Char literal vs lifetime: 'x' or '\...' vs 'a
        if bytes[i] == b'\'' {
            if i + 1 < len && bytes[i + 1] == b'\\' {
                i += 2;
                while i < len && bytes[i] != b'\'' && bytes[i] != b'\n' {
                    if bytes[i] == b'\\' {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                if i < len && bytes[i] == b'\'' {
                    i += 1;
                }
                out.push_str(" '' ");
                continue;
            }
            // Single-char literal `'x'` (UTF-8 aware)
            if let Some(ch) = source[i + 1..].chars().next() {
                let after = i + 1 + ch.len_utf8();
                if ch != '\'' && after < len && bytes[after] == b'\'' {
                    i = after + 1;
                    out.push_str(" '' ");
                    continue;
                }
            }
        }

        let ch = source[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

/// Normalizes whitespace around punctuation so `#[ trusted ]` -> `#[trusted]`,
/// `assume ( false )` -> `assume(false)`, `ensures ( true )` -> `ensures(true)`.
pub(crate) fn normalize_tokens(stripped: &str) -> String {
    let mut compact = String::with_capacity(stripped.len());
    let mut prev_space = false;

    for ch in stripped.chars() {
        if ch.is_whitespace() {
            if !prev_space && !compact.is_empty() {
                compact.push(' ');
                prev_space = true;
            }
            continue;
        }
        let is_punct = matches!(ch, '#' | '[' | ']' | '(' | ')' | ':' | '!' | ',');
        if is_punct && compact.ends_with(' ') {
            compact.pop();
        }
        compact.push(ch);
        prev_space = is_punct;
    }
    compact
}

pub(crate) fn contains_ident_pattern(haystack: &str, pattern: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut idx = 0usize;
    while let Some(rel) = haystack[idx..].find(pattern) {
        let start = idx + rel;
        let left_ok =
            start == 0 || (!bytes[start - 1].is_ascii_alphanumeric() && bytes[start - 1] != b'_');
        if left_ok {
            return true;
        }
        idx = start + 1;
    }
    false
}

/// Audits Rust/verifier source for proof escape hatches and vacuous `ensures(true)` tautologies.
/// Strips comments and string/char literals first to avoid false positives.
#[must_use]
pub fn audit_no_proof_escapes(source: &str, backend: &str) -> Vec<String> {
    let stripped = strip_comments_and_literals(source);
    let norm = normalize_tokens(&stripped);
    let mut findings = Vec::new();

    match backend {
        "creusot" => {
            if norm.contains("#[trusted]") {
                findings.push("#[trusted]".to_owned());
            }
            if norm.contains("#[creusot_contracts::trusted]")
                || norm.contains("#[::creusot_contracts::trusted]")
            {
                findings.push("#[creusot_contracts::trusted]".to_owned());
            }
            if contains_ident_pattern(&norm, "proof_assert!(false)") {
                findings.push("proof_assert!(false)".to_owned());
            }
        }
        "flux" => {
            if norm.contains("#[flux_rs::trusted]") || norm.contains("#[::flux_rs::trusted]") {
                findings.push("#[flux_rs::trusted]".to_owned());
            }
            if norm.contains("#[trusted]") {
                findings.push("#[trusted]".to_owned());
            }
            if contains_ident_pattern(&norm, "assume(false)") {
                findings.push("assume(false)".to_owned());
            }
        }
        "verus" => {
            if contains_ident_pattern(&norm, "admit(") {
                findings.push("admit(".to_owned());
            }
            if contains_ident_pattern(&norm, "assume(false)") {
                findings.push("assume(false)".to_owned());
            }
            if norm.contains("#[verifier::admit]") {
                findings.push("#[verifier::admit]".to_owned());
            }
            if norm.contains("#[verifier::external_body]") {
                findings.push("#[verifier::external_body]".to_owned());
            }
        }
        "kani" if contains_ident_pattern(&norm, "kani::assume(false)") => {
            findings.push("kani::assume(false)".to_owned());
        }
        _ => {}
    }

    if matches!(backend, "creusot" | "flux" | "verus")
        && contains_ident_pattern(&norm, "ensures(true)")
    {
        findings.push("ensures(true)".to_owned());
    }

    findings
}

/// Scans unique source files referenced by the given items for proof escape hatches.
/// Returns `file -> Vec<finding>` for any file with non-empty findings or unreadable source.
pub(crate) fn scan_item_files_for_escapes(
    root: &Path,
    items: &[&ContractItem],
    backend: &str,
) -> BTreeMap<String, Vec<String>> {
    let mut files: BTreeSet<&str> = BTreeSet::new();
    for item in items {
        files.insert(item.file.as_str());
    }
    let mut flagged = BTreeMap::new();
    for file in files {
        let full_path = root.join(file);
        match read_to_string_bounded(&full_path, MAX_SOURCE_BYTES) {
            Ok(src) => {
                let findings = audit_no_proof_escapes(&src, backend);
                if !findings.is_empty() {
                    flagged.insert(file.to_owned(), findings);
                }
            }
            Err(e) => {
                flagged.insert(
                    file.to_owned(),
                    vec![format!("failed reading source for escape audit ({e})")],
                );
            }
        }
    }
    flagged
}

fn select_backend(name: &str) -> Result<Box<dyn VerifierBackend>, String> {
    match name {
        "kani" => Ok(Box::new(KaniBackend)),
        "creusot" => Ok(Box::new(CreusotBackend)),
        "flux" => Ok(Box::new(FluxBackend)),
        "verus" => Ok(Box::new(VerusBackend)),
        other => Err(format!(
            "unsupported verify backend `{other}` (supported: `kani`, `creusot`, `flux`, `verus`)"
        )),
    }
}

pub fn run_verify(
    root: &Path,
    cfg: &RattleConfig,
    opts: &VerifyOptions,
) -> Result<VerifyOutput, String> {
    let backend = select_backend(&opts.backend)?;
    let bin_override = opts.resolved_verifier_bin();
    let backend_version = backend.probe_version(root, bin_override)?;

    let scope = if opts.include_private {
        Some(Scope::All)
    } else {
        None
    };
    let mut scan = scan_workspace(root, cfg, scope, None)?;
    if scan.manifest.workspace_root == "." {
        scan.manifest.workspace_root = root.to_string_lossy().into_owned();
    }

    let suite = backend.prepare(root, &scan.manifest, opts)?;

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
    struct PendingItem<'a> {
        idx: usize,
        cache_key: String,
        harness: &'a GeneratedHarness,
        had_struct_invariant: bool,
    }
    let mut pending: Vec<PendingItem<'_>> = Vec::new();

    for (idx, item) in updated_items.iter_mut().enumerate() {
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
                pending.push(PendingItem {
                    idx,
                    cache_key,
                    harness: gen_entry,
                    had_struct_invariant,
                });
            }
        }
    }

    if !pending.is_empty() {
        let batch_manifest = ContractManifest::new(
            scan.manifest.workspace_root.clone(),
            snapshot_items.clone(),
            scan.manifest.summary.tautology_warnings,
            scan.manifest.summary.opaque_violations,
        );
        if let Some(batch_res) =
            backend.run_batch(root, &batch_manifest, &suite, &backend_version, opts)
        {
            let outcomes = batch_res?;
            for p in pending {
                let item = &mut updated_items[p.idx];
                let (status, detail) = outcomes.get(&item.id).cloned().unwrap_or_else(|| {
                    (
                        ProofStatus::Inconclusive,
                        Some(format!(
                            "{} did not report a proof result for `{}`",
                            backend.name(),
                            item.id
                        )),
                    )
                });
                item.proof = ProofInfo {
                    status,
                    backend: Some(opts.backend.clone()),
                    backend_version: Some(backend_version.clone()),
                    harness: p.harness.harness_name.clone(),
                    unwind: opts.unwind,
                    cache_key: Some(p.cache_key),
                    detail,
                };
                cache.entries.insert(item.id.clone(), item.proof.clone());
            }
        } else {
            for p in pending {
                let item = &mut updated_items[p.idx];
                let (mut status, mut detail) =
                    backend.verify_item(root, p.harness, &backend_version, opts);
                if opts.backend == "kani"
                    && p.had_struct_invariant
                    && !p.harness.invariant_checked
                    && matches!(status, ProofStatus::Proved | ProofStatus::BoundedProved)
                {
                    status = ProofStatus::Skipped;
                    detail = Some("struct invariant omitted (no rattle-contracts dep)".to_owned());
                }
                item.proof = ProofInfo {
                    status,
                    backend: Some(opts.backend.clone()),
                    backend_version: Some(backend_version.clone()),
                    harness: p.harness.harness_name.clone(),
                    unwind: opts.unwind,
                    cache_key: Some(p.cache_key),
                    detail,
                };
                cache.entries.insert(item.id.clone(), item.proof.clone());
            }
        }
    }

    let mut diagnostics = Vec::new();
    for item in &updated_items {
        if !harnesses_by_id.contains_key(item.id.as_str()) {
            continue;
        }
        match item.proof.status {
            ProofStatus::Counterexample => {
                diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "proof_counterexample".to_owned(),
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    message: item.proof.detail.clone().unwrap_or_else(|| {
                        format!("{} found counterexample for `{}`", opts.backend, item.id)
                    }),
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

#[allow(dead_code)] // Retained for parity with v0.5.0 verify module API.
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
    run_verify(root, cfg, opts)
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

    #[test]
    fn audits_proof_escapes_and_ignores_comments_and_strings() {
        let clean = r#"
            /// Docs mentioning #[trusted], admit(), assume(false), ensures(true)
            /* Block comment /* nested #[verifier::external_body] */ */
            pub fn ok<'a>(x: &'a i32) -> i32 {
                let s = "admit() #[flux_rs::trusted] ensures(true)";
                let c = 'x';
                *x
            }
        "#;
        assert!(audit_no_proof_escapes(clean, "creusot").is_empty());
        assert!(audit_no_proof_escapes(clean, "flux").is_empty());
        assert!(audit_no_proof_escapes(clean, "verus").is_empty());
        assert!(audit_no_proof_escapes(clean, "kani").is_empty());

        assert_eq!(
            audit_no_proof_escapes("#[ trusted ]\npub fn f() {}", "creusot"),
            vec!["#[trusted]"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[creusot_contracts::trusted]\nfn f() {}", "creusot"),
            vec!["#[creusot_contracts::trusted]"]
        );
        assert_eq!(
            audit_no_proof_escapes("proof_assert!(false);", "creusot"),
            vec!["proof_assert!(false)"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[flux_rs::trusted]\nfn f() {}", "flux"),
            vec!["#[flux_rs::trusted]"]
        );
        assert_eq!(
            audit_no_proof_escapes("assume(false);", "flux"),
            vec!["assume(false)"]
        );
        assert_eq!(
            audit_no_proof_escapes("admit();\n#[verifier::external_body]", "verus"),
            vec!["admit(", "#[verifier::external_body]"]
        );
        assert_eq!(
            audit_no_proof_escapes("kani::assume(false);", "kani"),
            vec!["kani::assume(false)"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[ensures(true)]\nfn f() {}", "creusot"),
            vec!["ensures(true)"]
        );
    }
}

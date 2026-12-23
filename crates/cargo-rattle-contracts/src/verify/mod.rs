pub mod creusot;
pub mod flux;
pub mod kani;
pub mod verus;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rattle_ir::{
    BoundaryMap, ContractItem, ContractManifest, ContractStatus, ItemKind, ProofInfo, ProofStatus,
    build_boundary_map, validate_schema_version,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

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
        let content = format!("{json}\n");
        atomic_write_no_symlink(path, content.as_bytes(), "proof cache")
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
    pub jobs: usize,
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

/// Confines `path` within `root`, rejecting `..` traversal, symlink target leaves, and symlink escapes.
pub fn confine_path_to_root(root: &Path, path: &Path) -> Result<PathBuf, String> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!(
            "path `{}` escapes root via parent traversal (`..`)",
            path.display()
        ));
    }
    let canon_root = std::fs::canonicalize(root)
        .map_err(|e| format!("failed canonicalizing root `{}`: {e}", root.display()))?;
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else if root.is_relative() && !root.as_os_str().is_empty() && path.starts_with(root) {
        // Path was already resolved against a relative root (e.g. `examples/bank_account/tests/x.rs`).
        std::env::current_dir()
            .map_err(|e| format!("failed reading current directory: {e}"))?
            .join(path)
    } else {
        canon_root.join(path)
    };
    if let Ok(meta) = std::fs::symlink_metadata(&candidate)
        && meta.file_type().is_symlink()
    {
        return Err(format!("refusing symlink target `{}`", candidate.display()));
    }
    let mut curr = candidate.as_path();
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    loop {
        if curr.exists() {
            break;
        }
        if let Ok(meta) = std::fs::symlink_metadata(curr)
            && meta.file_type().is_symlink()
        {
            return Err(format!("refusing symlink ancestor `{}`", curr.display()));
        }
        let Some(name) = curr.file_name() else {
            return Err(format!(
                "path `{}` has no existing ancestor under `{}`",
                path.display(),
                root.display()
            ));
        };
        tail.push(name);
        let Some(parent) = curr.parent() else {
            return Err(format!(
                "path `{}` has no existing ancestor under `{}`",
                path.display(),
                root.display()
            ));
        };
        curr = parent;
    }
    let canon_ancestor = std::fs::canonicalize(curr)
        .map_err(|e| format!("failed canonicalizing `{}`: {e}", curr.display()))?;
    if !canon_ancestor.starts_with(&canon_root) {
        return Err(format!(
            "path `{}` escapes workspace root `{}`",
            path.display(),
            canon_root.display()
        ));
    }
    let mut resolved = canon_ancestor;
    for part in tail.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

fn atomic_write_no_symlink(path: &Path, bytes: &[u8], label: &str) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(format!(
            "refusing to write {label} to symlink `{}`",
            path.display()
        ));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
    }
    let pid = std::process::id();
    let tid: String = format!("{:?}", std::thread::current().id())
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp-{pid}-{tid}"));
    let _ = std::fs::remove_file(&tmp_path);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| format!("failed creating temp {label} {}: {e}", tmp_path.display()))?;
    if let Err(e) = file.write_all(bytes).and_then(|()| file.flush()) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("failed writing {label} {}: {e}", path.display()));
    }
    drop(file);
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("failed renaming {label} {}: {e}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn write_harness_file(path: &Path, code: &str) -> Result<(), String> {
    atomic_write_no_symlink(path, code.as_bytes(), "harness file")
}

pub(crate) fn write_harness_file_confined(
    root: &Path,
    path: &Path,
    code: &str,
) -> Result<(), String> {
    let confined = confine_path_to_root(root, path)?;
    atomic_write_no_symlink(&confined, code.as_bytes(), "harness file")
}

fn sha256_hex(input: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(input);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn build_call_adjacency(boundary: &BoundaryMap) -> BTreeMap<&str, Vec<&str>> {
    let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for edge in &boundary.edges {
        if edge.callee_resolved {
            adj.entry(edge.caller.as_str())
                .or_default()
                .push(edge.callee.as_str());
        }
    }
    adj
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
    pub adjacency: Option<&'a BTreeMap<&'a str, Vec<&'a str>>>,
    pub ctor_item_id: Option<&'a str>,
    pub owner_invariants: &'a [String],
    pub backend: &'a str,
    pub backend_version: Option<&'a str>,
    pub cargo_lock_hash: Option<&'a str>,
    pub rustc_version: Option<&'a str>,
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
    let contract_hash = sha256_hex(contract_buf.as_bytes());

    // 2) impl_hash: item.body_hash + transitive callee body_hashes (cycle-guarded) + ctor
    let owned_adj;
    let adj: &BTreeMap<&str, Vec<&str>> = if let Some(a) = params.adjacency {
        a
    } else {
        owned_adj = build_call_adjacency(params.boundary);
        &owned_adj
    };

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
    let impl_hash = sha256_hex(impl_buf.as_bytes());

    // 3) opts_hash: backend, backend_version, toolchain, arbitrary, type_bindings, unwind, include_private, invariant_checked
    let mut opts_buf = String::new();
    push_len_prefixed(&mut opts_buf, params.backend);
    push_len_prefixed(&mut opts_buf, params.backend_version.unwrap_or("<unknown>"));
    push_len_prefixed(&mut opts_buf, params.cargo_lock_hash.unwrap_or("<none>"));
    push_len_prefixed(&mut opts_buf, params.rustc_version.unwrap_or("<unknown>"));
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
    let opts_hash = sha256_hex(opts_buf.as_bytes());

    format!(
        "sha256:{}",
        sha256_hex(format!("{contract_hash}:{impl_hash}:{opts_hash}").as_bytes())
    )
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

/// Environment variables preserved when spawning verifier subprocesses.
/// Includes the 4 exact integration-test mock shim variables (`MOCK_BACKEND`,
/// `MOCK_MODE`, `MOCK_KANI_MODE`, `MOCK_KANI_LOG`) rather than a wildcard `MOCK_*`.
const VERIFIER_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "CARGO_HOME",
    "CARGO_TARGET_DIR",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "KANI_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    "TMPDIR",
    "TEMP",
    "TMP",
    "TERM",
    "LANG",
    "LC_ALL",
    "RUSTC",
    "CARGO",
    "USER",
    "LOGNAME",
    "FLUX_HOME",
    "WHY3_HOME",
    "Z3_PATH",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "LOCALAPPDATA",
    "APPDATA",
    "PROGRAMFILES",
    "NUMBER_OF_PROCESSORS",
    "MOCK_BACKEND",
    "MOCK_MODE",
    "MOCK_KANI_MODE",
    "MOCK_KANI_LOG",
];

fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pid = child.id();
        let _ = Command::new("kill")
            .args(["-KILL", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub(crate) fn run_command_with_timeout(
    mut cmd: Command,
    root: &Path,
    label: &str,
    timeout_secs: u64,
) -> Result<(String, String, bool, bool), String> {
    let explicit_envs: Vec<(std::ffi::OsString, Option<std::ffi::OsString>)> = cmd
        .get_envs()
        .map(|(k, v)| (k.to_os_string(), v.map(std::ffi::OsStr::to_os_string)))
        .collect();
    let preserved_env: Vec<(&str, std::ffi::OsString)> = VERIFIER_ENV_ALLOWLIST
        .iter()
        .filter_map(|&k| std::env::var_os(k).map(|v| (k, v)))
        .collect();
    cmd.env_clear();
    for (k, v) in preserved_env {
        cmd.env(k, v);
    }
    for (k, v) in explicit_envs {
        match v {
            Some(val) => {
                cmd.env(k, val);
            }
            None => {
                cmd.env_remove(k);
            }
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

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
    let mut poll_ms = 10u64;
    let exit_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if start.elapsed() >= limit {
                    timed_out = true;
                    kill_process_tree(&mut child);
                    break false;
                }
                std::thread::sleep(Duration::from_millis(poll_ms));
                poll_ms = match poll_ms {
                    10 => 20,
                    20 => 50,
                    _ => 100,
                };
            }
            Err(e) => {
                kill_process_tree(&mut child);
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

fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    for (offset, &b) in bytes[open_idx..].iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_idx + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn has_cfg_attr_escape(norm: &str) -> bool {
    let needle = "#[cfg_attr(";
    let mut idx = 0usize;
    while let Some(rel) = norm[idx..].find(needle) {
        let open_paren = idx + rel + needle.len() - 1;
        if let Some(close_paren) = find_matching_paren(norm, open_paren) {
            let inner = &norm[open_paren + 1..close_paren];
            if contains_ident_pattern(inner, "trusted")
                || contains_ident_pattern(inner, "external_body")
                || contains_ident_pattern(inner, "admit")
            {
                return true;
            }
            idx = close_paren + 1;
        } else {
            break;
        }
    }
    false
}

fn is_trivial_eq_expr(expr: &str) -> bool {
    let trimmed = expr.trim();
    let Some((lhs, rhs)) = trimmed.split_once("==") else {
        return false;
    };
    if rhs.contains("==") {
        return false;
    }
    let l = lhs.trim();
    let r = rhs.trim();
    !l.is_empty() && l == r
}

fn has_vacuous_ensures_eq(norm: &str) -> Option<String> {
    let bytes = norm.as_bytes();
    let needle = "ensures(";
    let mut idx = 0usize;
    while let Some(rel) = norm[idx..].find(needle) {
        let start = idx + rel;
        let left_ok =
            start == 0 || (!bytes[start - 1].is_ascii_alphanumeric() && bytes[start - 1] != b'_');
        let open_paren = start + needle.len() - 1;
        if left_ok && let Some(close_paren) = find_matching_paren(norm, open_paren) {
            let inner = &norm[open_paren + 1..close_paren];
            if is_trivial_eq_expr(inner) {
                return Some(format!("ensures({})", inner.trim()));
            }
            idx = close_paren + 1;
        } else {
            idx = start + 1;
        }
    }
    None
}

fn push_unique(findings: &mut Vec<String>, item: impl Into<String>) {
    let s = item.into();
    if !findings.contains(&s) {
        findings.push(s);
    }
}

struct EscapeAstVisitor<'a> {
    backend: &'a str,
    findings: &'a mut Vec<String>,
}

impl EscapeAstVisitor<'_> {
    fn check_macro(&mut self, mac: &syn::Macro) {
        if mac
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident == "include")
        {
            push_unique(self.findings, "include!(");
        }
    }
}

impl<'ast> syn::visit::Visit<'ast> for EscapeAstVisitor<'_> {
    fn visit_attribute(&mut self, attr: &'ast syn::Attribute) {
        if attr.path().is_ident("doc") {
            return;
        }
        let path_str: String = attr
            .path()
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect::<Vec<_>>()
            .join("::");

        match (self.backend, path_str.as_str()) {
            ("creusot", "trusted") | ("flux", "trusted") => {
                push_unique(self.findings, "#[trusted]");
            }
            ("creusot", "creusot_contracts::trusted") => {
                push_unique(self.findings, "#[creusot_contracts::trusted]");
            }
            ("flux", "flux_rs::trusted") => {
                push_unique(self.findings, "#[flux_rs::trusted]");
            }
            ("verus", "verifier::admit") => {
                push_unique(self.findings, "#[verifier::admit]");
            }
            ("verus", "verifier::external_body") => {
                push_unique(self.findings, "#[verifier::external_body]");
            }
            ("verus", "verifier::trusted") => {
                push_unique(self.findings, "#[verifier::trusted]");
            }
            ("verus", "verifier") => {
                if let syn::Meta::List(list) = &attr.meta {
                    let norm_args = normalize_tokens(&list.tokens.to_string());
                    if contains_ident_pattern(&norm_args, "external_body") {
                        push_unique(self.findings, "#[verifier(external_body)]");
                    }
                    if contains_ident_pattern(&norm_args, "trusted") {
                        push_unique(self.findings, "#[verifier(trusted)]");
                    }
                    if contains_ident_pattern(&norm_args, "admit") {
                        push_unique(self.findings, "#[verifier(admit)]");
                    }
                }
            }
            (_, "cfg_attr") => {
                if let syn::Meta::List(list) = &attr.meta {
                    let raw = list.tokens.to_string();
                    if let Some((_, rest)) = raw.split_once(',') {
                        let norm_rest = normalize_tokens(rest);
                        if contains_ident_pattern(&norm_rest, "trusted")
                            || contains_ident_pattern(&norm_rest, "external_body")
                            || contains_ident_pattern(&norm_rest, "admit")
                        {
                            push_unique(self.findings, "#[cfg_attr(...,trusted)]");
                        }
                    }
                }
            }
            _ => {}
        }

        syn::visit::visit_attribute(self, attr);
    }

    fn visit_item_macro(&mut self, item_macro: &'ast syn::ItemMacro) {
        if item_macro.mac.path.is_ident("macro_rules") {
            let norm_mac = normalize_tokens(&item_macro.mac.tokens.to_string());
            if contains_ident_pattern(&norm_mac, "admit")
                || contains_ident_pattern(&norm_mac, "external_body")
                || contains_ident_pattern(&norm_mac, "trusted")
                || contains_ident_pattern(&norm_mac, "assume(false)")
            {
                push_unique(self.findings, "macro_rules! proof escape");
            }
        }
        self.check_macro(&item_macro.mac);
        syn::visit::visit_item_macro(self, item_macro);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.check_macro(mac);
        syn::visit::visit_macro(self, mac);
    }
}

/// Audits Rust/verifier source for proof escape hatches and vacuous `ensures(true)` / `lhs==lhs` tautologies.
/// Strips comments and string/char literals first, then runs a fail-closed `syn::parse_file` AST pass.
#[must_use]
pub fn audit_no_proof_escapes(source: &str, backend: &str) -> Vec<String> {
    let stripped = strip_comments_and_literals(source);
    let norm = normalize_tokens(&stripped);
    let mut findings = Vec::new();

    match backend {
        "creusot" => {
            if norm.contains("#[trusted]") {
                push_unique(&mut findings, "#[trusted]");
            }
            if norm.contains("#[creusot_contracts::trusted]")
                || norm.contains("#[::creusot_contracts::trusted]")
            {
                push_unique(&mut findings, "#[creusot_contracts::trusted]");
            }
            if contains_ident_pattern(&norm, "proof_assert!(false)") {
                push_unique(&mut findings, "proof_assert!(false)");
            }
        }
        "flux" => {
            if norm.contains("#[flux_rs::trusted]") || norm.contains("#[::flux_rs::trusted]") {
                push_unique(&mut findings, "#[flux_rs::trusted]");
            }
            if norm.contains("#[trusted]") {
                push_unique(&mut findings, "#[trusted]");
            }
            if contains_ident_pattern(&norm, "assume(false)") {
                push_unique(&mut findings, "assume(false)");
            }
        }
        "verus" => {
            if contains_ident_pattern(&norm, "admit(") {
                push_unique(&mut findings, "admit(");
            }
            if contains_ident_pattern(&norm, "assume(false)") {
                push_unique(&mut findings, "assume(false)");
            }
            if norm.contains("#[verifier::admit]") {
                push_unique(&mut findings, "#[verifier::admit]");
            }
            if norm.contains("#[verifier::external_body]") {
                push_unique(&mut findings, "#[verifier::external_body]");
            }
            if norm.contains("#[::verifier::external_body]") {
                push_unique(&mut findings, "#[::verifier::external_body]");
            }
            if norm.contains("#[verifier(external_body)]") {
                push_unique(&mut findings, "#[verifier(external_body)]");
            }
            if norm.contains("#[verifier::trusted]") {
                push_unique(&mut findings, "#[verifier::trusted]");
            }
            if norm.contains("#[::verifier::trusted]") {
                push_unique(&mut findings, "#[::verifier::trusted]");
            }
        }
        "kani" if contains_ident_pattern(&norm, "kani::assume(false)") => {
            push_unique(&mut findings, "kani::assume(false)");
        }
        _ => {}
    }

    if has_cfg_attr_escape(&norm) {
        push_unique(&mut findings, "#[cfg_attr(...,trusted)]");
    }
    if contains_ident_pattern(&norm, "include!(") {
        push_unique(&mut findings, "include!(");
    }

    if matches!(backend, "creusot" | "flux" | "verus") {
        if contains_ident_pattern(&norm, "ensures(true)") {
            push_unique(&mut findings, "ensures(true)");
        }
        if let Some(vacuous) = has_vacuous_ensures_eq(&norm) {
            push_unique(&mut findings, vacuous);
        }
    }

    match syn::parse_file(source) {
        Ok(file) => {
            let mut visitor = EscapeAstVisitor {
                backend,
                findings: &mut findings,
            };
            syn::visit::visit_file(&mut visitor, &file);
        }
        Err(_) => {
            push_unique(&mut findings, "unparseable source (fail-closed)");
        }
    }

    findings
}

const MAX_SRC_AUDIT_FILES: usize = 2000;

/// Walks `root/src/**/*.rs` (bounded max 2000 files, max 16MB/file, skips symlinks/target/tests)
/// and audits each file for proof escape hatches.
pub(crate) fn scan_crate_src_for_escapes(
    root: &Path,
    backend: &str,
) -> BTreeMap<String, Vec<String>> {
    let mut flagged = BTreeMap::new();
    let src_dir = root.join("src");
    let Ok(src_meta) = std::fs::symlink_metadata(&src_dir) else {
        return flagged;
    };
    if src_meta.file_type().is_symlink() || !src_meta.is_dir() {
        return flagged;
    }

    let mut stack = vec![src_dir];
    let mut seen_files = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                if matches!(entry.file_name().to_str(), Some("target" | "tests")) {
                    continue;
                }
                stack.push(path);
            } else if ft.is_file() && path.extension().and_then(|e| e.to_str()) == Some("rs") {
                seen_files += 1;
                if seen_files > MAX_SRC_AUDIT_FILES {
                    return flagged;
                }
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                match read_to_string_bounded(&path, MAX_SOURCE_BYTES) {
                    Ok(src) => {
                        let findings = audit_no_proof_escapes(&src, backend);
                        if !findings.is_empty() {
                            flagged.insert(rel, findings);
                        }
                    }
                    Err(e) => {
                        flagged.insert(
                            rel,
                            vec![format!("failed reading source for escape audit ({e})")],
                        );
                    }
                }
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
    let adjacency = build_call_adjacency(&boundary);
    let cargo_lock_hash = read_to_string_bounded(&root.join("Cargo.lock"), MAX_SOURCE_BYTES)
        .ok()
        .map(|s| sha256_hex(s.as_bytes()));
    let rustc_version = probe_command_version(
        Command::new("rustc"),
        root,
        "rustc",
        "rustc",
        "install Rust toolchain",
    )
    .ok();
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
                adjacency: Some(&adjacency),
                ctor_item_id: gen_entry.ctor_item_id.as_deref(),
                owner_invariants,
                backend: &opts.backend,
                backend_version: Some(&backend_version),
                cargo_lock_hash: cargo_lock_hash.as_deref(),
                rustc_version: rustc_version.as_deref(),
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
            adjacency: None,
            ctor_item_id: None,
            owner_invariants: &[],
            backend: "kani",
            backend_version: Some("0.58.0"),
            cargo_lock_hash: Some("lock_v1"),
            rustc_version: Some("rustc 1.88.0"),
            arbitrary: false,
            type_bindings: &bindings,
            unwind: None,
            include_private: false,
            invariant_checked: false,
        });
        assert!(k1.starts_with("sha256:"));

        let b_changed = mk_item("src::lib::b", "hash_b_2", vec!["src::lib::a"]);
        let manifest2 = ContractManifest::new(".", vec![a, b_changed], 0, 0);
        let boundary2 = build_boundary_map(&manifest2);
        let map2: BTreeMap<&str, &ContractItem> =
            manifest2.items.iter().map(|i| (i.id.as_str(), i)).collect();

        let k2 = compute_proof_cache_key(&CacheKeyParams {
            item: &manifest2.items[0],
            items_by_id: &map2,
            boundary: &boundary2,
            adjacency: None,
            ctor_item_id: None,
            owner_invariants: &[],
            backend: "kani",
            backend_version: Some("0.58.0"),
            cargo_lock_hash: Some("lock_v1"),
            rustc_version: Some("rustc 1.88.0"),
            arbitrary: false,
            type_bindings: &bindings,
            unwind: None,
            include_private: false,
            invariant_checked: false,
        });
        assert_ne!(k1, k2);

        let k_lock = compute_proof_cache_key(&CacheKeyParams {
            item: &manifest1.items[0],
            items_by_id: &map1,
            boundary: &boundary1,
            adjacency: None,
            ctor_item_id: None,
            owner_invariants: &[],
            backend: "kani",
            backend_version: Some("0.58.0"),
            cargo_lock_hash: Some("lock_v2"),
            rustc_version: Some("rustc 1.88.0"),
            arbitrary: false,
            type_bindings: &bindings,
            unwind: None,
            include_private: false,
            invariant_checked: false,
        });
        assert_ne!(k1, k_lock);

        let k_rustc = compute_proof_cache_key(&CacheKeyParams {
            item: &manifest1.items[0],
            items_by_id: &map1,
            boundary: &boundary1,
            adjacency: None,
            ctor_item_id: None,
            owner_invariants: &[],
            backend: "kani",
            backend_version: Some("0.58.0"),
            cargo_lock_hash: Some("lock_v1"),
            rustc_version: Some("rustc 1.89.0"),
            arbitrary: false,
            type_bindings: &bindings,
            unwind: None,
            include_private: false,
            invariant_checked: false,
        });
        assert_ne!(k1, k_rustc);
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
                let s = "admit() #[flux_rs::trusted] ensures(true) include!(\"x\")";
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
            audit_no_proof_escapes("fn f() { proof_assert!(false); }", "creusot"),
            vec!["proof_assert!(false)"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[flux_rs::trusted]\nfn f() {}", "flux"),
            vec!["#[flux_rs::trusted]"]
        );
        assert_eq!(
            audit_no_proof_escapes("fn f() { assume(false); }", "flux"),
            vec!["assume(false)"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[verifier::external_body]\nfn f() { admit(); }", "verus"),
            vec!["admit(", "#[verifier::external_body]"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[::verifier::external_body]\nfn f() {}", "verus"),
            vec!["#[::verifier::external_body]", "#[verifier::external_body]"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[verifier(external_body)]\nfn f() {}", "verus"),
            vec!["#[verifier(external_body)]"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[::verifier::trusted]\nfn f() {}", "verus"),
            vec!["#[::verifier::trusted]", "#[verifier::trusted]"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[cfg_attr(all(), trusted)]\nfn f() {}", "creusot"),
            vec!["#[cfg_attr(...,trusted)]"]
        );
        assert_eq!(
            audit_no_proof_escapes("fn f() { kani::assume(false); }", "kani"),
            vec!["kani::assume(false)"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[ensures(true)]\nfn f() {}", "creusot"),
            vec!["ensures(true)"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[ensures(1 == 1)]\nfn f() {}", "creusot"),
            vec!["ensures(1 == 1)"]
        );
        assert_eq!(
            audit_no_proof_escapes("#[ensures(x == x)]\nfn f(x: i32) {}", "flux"),
            vec!["ensures(x == x)"]
        );
        assert_eq!(
            audit_no_proof_escapes("include!(\"evil.rs\");", "kani"),
            vec!["include!("]
        );
        assert_eq!(
            audit_no_proof_escapes("macro_rules! sneaky { () => { admit(); }; }", "kani"),
            vec!["macro_rules! proof escape"]
        );
        assert_eq!(
            audit_no_proof_escapes("fn broken( {", "creusot"),
            vec!["unparseable source (fail-closed)"]
        );
    }

    #[test]
    fn confine_path_rejects_parent_traversal_and_symlinks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let ok = confine_path_to_root(root, Path::new("target/rattle/harness.rs"));
        assert!(ok.is_ok());

        let err = confine_path_to_root(root, Path::new("../escape.rs"));
        assert!(err.is_err());

        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().expect("outside");
            let outside_file = outside.path().join("secret.rs");
            std::fs::write(&outside_file, "// secret").expect("write");
            let link_file = root.join("link.rs");
            std::os::unix::fs::symlink(&outside_file, &link_file).expect("symlink");
            assert!(confine_path_to_root(root, Path::new("link.rs")).is_err());
            assert!(write_harness_file(&link_file, "fn f() {}").is_err());

            let link_dir = root.join("linked_dir");
            std::os::unix::fs::symlink(outside.path(), &link_dir).expect("symlink dir");
            assert!(confine_path_to_root(root, Path::new("linked_dir/new.rs")).is_err());
        }
    }

    #[test]
    fn scan_crate_src_for_escapes_walks_src_and_skips_tests() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).expect("mkdir src");
        std::fs::create_dir_all(root.join("tests")).expect("mkdir tests");
        std::fs::write(root.join("src/lib.rs"), "#[trusted]\npub fn f() {}\n").expect("write src");
        std::fs::write(root.join("tests/t.rs"), "#[trusted]\npub fn t() {}\n")
            .expect("write tests");

        let flagged = scan_crate_src_for_escapes(root, "creusot");
        assert!(flagged.contains_key("src/lib.rs"));
        assert!(!flagged.contains_key("tests/t.rs"));
    }
}

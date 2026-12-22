use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_JSON_BYTES: u64 = 64 * 1024 * 1024;

/// Reads a regular file up to `max_bytes` to prevent OOM or hang on oversized/special files.
pub fn read_to_string_bounded(path: &Path, max_bytes: u64) -> Result<String, String> {
    let file = File::open(path).map_err(|e| format!("failed opening {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("failed inspecting {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "refusing to read non-regular file: {}",
            path.display()
        ));
    }
    if meta.len() > max_bytes {
        return Err(format!(
            "file {} exceeds maximum allowed size ({} > {} bytes)",
            path.display(),
            meta.len(),
            max_bytes
        ));
    }
    let mut buf = String::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_string(&mut buf)
        .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "file {} grew past maximum allowed size ({} bytes)",
            path.display(),
            max_bytes
        ));
    }
    Ok(buf)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RattleConfig {
    pub policy: PolicyConfig,
    pub ratchet: RatchetConfig,
    pub paths: PathsConfig,
    pub verify: VerifyConfig,
}

fn default_verify_jobs() -> usize {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VerifyConfig {
    pub backend: String,
    pub harness_path: PathBuf,
    pub cache_path: PathBuf,
    pub unwind: Option<u32>,
    pub timeout_secs: u64,
    #[serde(default = "default_verify_jobs")]
    pub jobs: usize,
    pub require_proved: bool,
    pub arbitrary: bool,
    pub type_bindings: BTreeMap<String, String>,
    pub kani_bin: Option<PathBuf>,
    #[serde(default)]
    pub verifier_bin: Option<PathBuf>,
}

impl Default for VerifyConfig {
    fn default() -> Self {
        Self {
            backend: "kani".to_owned(),
            harness_path: PathBuf::from("tests/rattle_kani.rs"),
            cache_path: PathBuf::from("target/rattle-proof-cache.json"),
            unwind: None,
            timeout_secs: 120,
            jobs: 1,
            require_proved: false,
            arbitrary: false,
            type_bindings: BTreeMap::new(),
            kani_bin: None,
            verifier_bin: None,
        }
    }
}

impl VerifyConfig {
    #[must_use]
    pub fn resolved_verifier_bin(&self) -> Option<&Path> {
        self.verifier_bin.as_deref().or(self.kani_bin.as_deref())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Pub,
    PubCrate,
    All,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
    pub default_scope: Scope,
    pub require_exempt_reason_min_len: usize,
    pub banned_exempt_reasons: Vec<String>,
    pub require_exempt_owner: bool,
    pub enforce_exempt_expiry: bool,
    pub warn_tautology: bool,
    pub deny_tautology: bool,
    pub purity_denied_methods: Vec<String>,
    pub purity_denied_macros: Vec<String>,
    #[serde(default)]
    pub external_contract_attrs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RatchetConfig {
    pub baseline: PathBuf,
    pub allow_growth: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PathsConfig {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            default_scope: Scope::Pub,
            require_exempt_reason_min_len: 10,
            banned_exempt_reasons: vec![
                "todo".to_owned(),
                "fixme".to_owned(),
                "trivial".to_owned(),
                "none".to_owned(),
                "n/a".to_owned(),
                "skip".to_owned(),
                "later".to_owned(),
                "temp".to_owned(),
            ],
            require_exempt_owner: false,
            enforce_exempt_expiry: true,
            warn_tautology: true,
            deny_tautology: false,
            purity_denied_methods: vec![
                "push".to_owned(),
                "pop".to_owned(),
                "insert".to_owned(),
                "remove".to_owned(),
                "clear".to_owned(),
                "write".to_owned(),
                "send".to_owned(),
                "set".to_owned(),
            ],
            purity_denied_macros: vec![
                "println".to_owned(),
                "eprintln".to_owned(),
                "print".to_owned(),
                "eprint".to_owned(),
                "dbg".to_owned(),
                "todo".to_owned(),
                "unimplemented".to_owned(),
            ],
            external_contract_attrs: Vec::new(),
        }
    }
}

impl Default for RatchetConfig {
    fn default() -> Self {
        Self {
            baseline: PathBuf::from("rattle-baseline.json"),
            allow_growth: false,
        }
    }
}

impl Default for PathsConfig {
    fn default() -> Self {
        Self {
            include: vec!["src/**/*.rs".to_owned()],
            exclude: vec![
                "target/**".to_owned(),
                "**/tests/**".to_owned(),
                "**/benches/**".to_owned(),
                "**/examples/**".to_owned(),
            ],
        }
    }
}

impl RattleConfig {
    pub fn load_or_default(root: &Path, explicit: Option<&Path>) -> Result<Self, String> {
        let candidate = match explicit {
            Some(p) => p.to_path_buf(),
            None => root.join("rattle.toml"),
        };
        if !candidate.exists() {
            if explicit.is_some() {
                return Err(format!("config file not found: {}", candidate.display()));
            }
            return Ok(Self::default());
        }
        let raw = read_to_string_bounded(&candidate, MAX_SOURCE_BYTES)?;
        toml::from_str(&raw).map_err(|e| format!("invalid TOML in {}: {e}", candidate.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_to_string_bounded_rejects_oversized_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("big.rs");
        std::fs::write(&path, "a".repeat(256)).expect("write");
        assert!(read_to_string_bounded(&path, 256).is_ok());
        let err = read_to_string_bounded(&path, 100).unwrap_err();
        assert!(err.contains("exceeds maximum allowed size"), "{err}");
    }

    #[test]
    fn config_parses_with_and_without_external_contract_attrs() {
        let legacy: RattleConfig =
            toml::from_str("[policy]\ndefault_scope = \"pub\"\n").expect("legacy config");
        assert!(legacy.policy.external_contract_attrs.is_empty());

        let with_ext: RattleConfig = toml::from_str(
            "[policy]\nexternal_contract_attrs = [\"contracts::requires\", \"kani::ensures\"]\n",
        )
        .expect("extended config");
        assert_eq!(
            with_ext.policy.external_contract_attrs,
            vec!["contracts::requires", "kani::ensures"]
        );
    }
}

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{MAX_JSON_BYTES, read_to_string_bounded};
use crate::scanner::Diagnostic;

pub const BASELINE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BaselineEntry {
    pub id: String,
    pub file: String,
    pub rule: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaselineFile {
    pub schema_version: u32,
    pub entries: Vec<BaselineEntry>,
}

impl BaselineFile {
    #[must_use]
    pub fn from_diagnostics(diags: &[Diagnostic]) -> Self {
        let mut set = BTreeSet::new();
        for d in diags {
            if d.baseline_eligible {
                set.insert(BaselineEntry {
                    id: d.item_id.clone(),
                    file: d.file.clone(),
                    rule: d.rule.clone(),
                });
            }
        }
        Self {
            schema_version: BASELINE_SCHEMA_VERSION,
            entries: set.into_iter().collect(),
        }
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = read_to_string_bounded(path, MAX_JSON_BYTES)?;
        serde_json::from_str(&raw)
            .map_err(|e| format!("invalid baseline JSON {}: {e}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed serializing baseline: {e}"))?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
        }
        std::fs::write(path, format!("{json}\n"))
            .map_err(|e| format!("failed writing baseline {}: {e}", path.display()))
    }

    #[must_use]
    pub fn key_set(&self) -> BTreeSet<(String, String, String)> {
        self.entries
            .iter()
            .map(|e| (e.id.clone(), e.file.clone(), e.rule.clone()))
            .collect()
    }

    /// Computes new entries introduced compared to `self`.
    #[must_use]
    pub fn new_entries_in(&self, candidate: &Self) -> Vec<BaselineEntry> {
        let existing = self.key_set();
        candidate
            .entries
            .iter()
            .filter(|e| !existing.contains(&(e.id.clone(), e.file.clone(), e.rule.clone())))
            .cloned()
            .collect()
    }

    /// Computes entries resolved compared to `self`.
    #[must_use]
    pub fn resolved_entries_in(&self, candidate: &Self) -> Vec<BaselineEntry> {
        let next = candidate.key_set();
        self.entries
            .iter()
            .filter(|e| !next.contains(&(e.id.clone(), e.file.clone(), e.rule.clone())))
            .cloned()
            .collect()
    }
}

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::manifest::{
    ContractItem, ContractManifest, ContractStatus, ProofStatus, MANIFEST_SCHEMA_VERSION,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    ContractAdded,
    ContractRemoved,
    PreconditionChanged,
    PostconditionChanged,
    InvariantChanged,
    LoopInvariantChanged,
    SpecRefChanged,
    ExemptionAdded,
    ExemptionRemoved,
    ExemptionReasonChanged,
    OpaqueBoundaryChanged,
    ImplOnlyChanged,
    ProofStatusChanged,
}

impl DiffKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ContractAdded => "ContractAdded",
            Self::ContractRemoved => "ContractRemoved",
            Self::PreconditionChanged => "PreconditionChanged",
            Self::PostconditionChanged => "PostconditionChanged",
            Self::InvariantChanged => "InvariantChanged",
            Self::LoopInvariantChanged => "LoopInvariantChanged",
            Self::SpecRefChanged => "SpecRefChanged",
            Self::ExemptionAdded => "ExemptionAdded",
            Self::ExemptionRemoved => "ExemptionRemoved",
            Self::ExemptionReasonChanged => "ExemptionReasonChanged",
            Self::OpaqueBoundaryChanged => "OpaqueBoundaryChanged",
            Self::ImplOnlyChanged => "ImplOnlyChanged",
            Self::ProofStatusChanged => "ProofStatusChanged",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffEntry {
    pub id: String,
    pub file: String,
    pub line: usize,
    pub kinds: Vec<DiffKind>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub old_requires: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_requires: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub old_ensures: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_ensures: Vec<String>,
}

fn default_schema_v1() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestDiff {
    #[serde(default = "default_schema_v1")]
    pub schema_version: u32,
    pub entries: Vec<DiffEntry>,
    pub has_removed_contracts: bool,
}

fn has_contract_clauses(item: &ContractItem) -> bool {
    item.status == ContractStatus::Contracted
        || !item.requires.is_empty()
        || !item.ensures.is_empty()
        || !item.invariants.is_empty()
        || !item.loop_invariants.is_empty()
}

#[must_use]
pub fn diff_manifests(old: &ContractManifest, new: &ContractManifest) -> ManifestDiff {
    let old_map: BTreeMap<&str, &ContractItem> =
        old.items.iter().map(|i| (i.id.as_str(), i)).collect();
    let new_map: BTreeMap<&str, &ContractItem> =
        new.items.iter().map(|i| (i.id.as_str(), i)).collect();

    let mut all_ids: Vec<&str> = old_map
        .keys()
        .chain(new_map.keys())
        .copied()
        .collect::<Vec<_>>();
    all_ids.sort_unstable();
    all_ids.dedup();

    let mut entries = Vec::new();
    let mut has_removed_contracts = false;

    for id in all_ids {
        match (old_map.get(id), new_map.get(id)) {
            (None, Some(n)) => {
                let mut kinds = Vec::new();
                if has_contract_clauses(n) {
                    kinds.push(DiffKind::ContractAdded);
                }
                if n.exempt.is_some() {
                    kinds.push(DiffKind::ExemptionAdded);
                }
                if n.opaque {
                    kinds.push(DiffKind::OpaqueBoundaryChanged);
                }
                if n.proof.status != ProofStatus::NotChecked {
                    kinds.push(DiffKind::ProofStatusChanged);
                }
                if !kinds.is_empty() {
                    entries.push(DiffEntry {
                        id: n.id.clone(),
                        file: n.file.clone(),
                        line: n.line,
                        summary: format!(
                            "Added item with {}",
                            kinds
                                .iter()
                                .map(|k| k.label())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        kinds,
                        old_requires: Vec::new(),
                        new_requires: n.requires.clone(),
                        old_ensures: Vec::new(),
                        new_ensures: n.ensures.clone(),
                    });
                }
            }
            (Some(o), None) => {
                let mut kinds = Vec::new();
                if has_contract_clauses(o) {
                    kinds.push(DiffKind::ContractRemoved);
                    has_removed_contracts = true;
                }
                if o.opaque {
                    kinds.push(DiffKind::OpaqueBoundaryChanged);
                }
                if o.exempt.is_some() {
                    kinds.push(DiffKind::ExemptionRemoved);
                }
                if !kinds.is_empty() {
                    entries.push(DiffEntry {
                        id: o.id.clone(),
                        file: o.file.clone(),
                        line: o.line,
                        summary: format!(
                            "Removed item ({})",
                            kinds
                                .iter()
                                .map(|k| k.label())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        kinds,
                        old_requires: o.requires.clone(),
                        new_requires: Vec::new(),
                        old_ensures: o.ensures.clone(),
                        new_ensures: Vec::new(),
                    });
                }
            }
            (Some(o), Some(n)) => {
                let mut kinds = Vec::new();
                let had_contract = has_contract_clauses(o);
                let has_contract = has_contract_clauses(n);

                if !had_contract && has_contract {
                    kinds.push(DiffKind::ContractAdded);
                } else if had_contract && !has_contract {
                    kinds.push(DiffKind::ContractRemoved);
                    has_removed_contracts = true;
                } else {
                    if o.requires != n.requires {
                        kinds.push(DiffKind::PreconditionChanged);
                    }
                    if o.ensures != n.ensures {
                        kinds.push(DiffKind::PostconditionChanged);
                    }
                    if o.invariants != n.invariants {
                        kinds.push(DiffKind::InvariantChanged);
                    }
                    if o.loop_invariants != n.loop_invariants {
                        kinds.push(DiffKind::LoopInvariantChanged);
                    }
                    if o.spec_refs != n.spec_refs {
                        kinds.push(DiffKind::SpecRefChanged);
                    }
                }

                match (&o.exempt, &n.exempt) {
                    (None, Some(_)) => kinds.push(DiffKind::ExemptionAdded),
                    (Some(_), None) => kinds.push(DiffKind::ExemptionRemoved),
                    (Some(oe), Some(ne)) if oe != ne => {
                        kinds.push(DiffKind::ExemptionReasonChanged)
                    }
                    _ => {}
                }

                if o.opaque != n.opaque {
                    kinds.push(DiffKind::OpaqueBoundaryChanged);
                }

                if kinds.is_empty() && o.body_hash != n.body_hash {
                    kinds.push(DiffKind::ImplOnlyChanged);
                }

                if o.proof.status != n.proof.status {
                    kinds.push(DiffKind::ProofStatusChanged);
                }

                if !kinds.is_empty() {
                    let labels = kinds
                        .iter()
                        .map(|k| k.label())
                        .collect::<Vec<_>>()
                        .join(", ");
                    entries.push(DiffEntry {
                        id: n.id.clone(),
                        file: n.file.clone(),
                        line: n.line,
                        summary: labels,
                        kinds,
                        old_requires: o.requires.clone(),
                        new_requires: n.requires.clone(),
                        old_ensures: o.ensures.clone(),
                        new_ensures: n.ensures.clone(),
                    });
                }
            }
            (None, None) => unreachable!(),
        }
    }

    ManifestDiff {
        schema_version: MANIFEST_SCHEMA_VERSION,
        entries,
        has_removed_contracts,
    }
}

fn escape_md_cell(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '|' => out.push_str("\\|"),
            '\r' | '\n' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

impl ManifestDiff {
    #[must_use]
    pub fn to_markdown(&self) -> String {
        if self.entries.is_empty() {
            return "## Rattle Contract Diff\n\nNo contract or implementation changes detected.\n"
                .to_owned();
        }
        let mut out = String::from(
            "## Rattle Contract Diff\n\n| Item | Location | Changes |\n| :--- | :--- | :--- |\n",
        );
        for entry in &self.entries {
            let _ = writeln!(
                out,
                "| `{}` | `{}:{}` | {} |",
                escape_md_cell(&entry.id),
                escape_md_cell(&entry.file),
                entry.line,
                escape_md_cell(&entry.summary),
            );
        }
        if self.has_removed_contracts {
            out.push_str("\n> **Warning:** One or more contracts were removed.\n");
        }
        out
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{ExemptionInfo, ItemKind, ProofInfo, Visibility};

    fn sample_item(id: &str, req: &[&str], ens: &[&str], hash: &str) -> ContractItem {
        ContractItem {
            id: id.to_owned(),
            kind: ItemKind::Fn,
            visibility: Visibility::Pub,
            file: "src/lib.rs".to_owned(),
            line: 10,
            signature: format!("pub fn {id}()"),
            generics: Vec::new(),
            status: if req.is_empty() && ens.is_empty() {
                ContractStatus::Missing
            } else {
                ContractStatus::Contracted
            },
            opaque: false,
            inputs: Vec::new(),
            output_ty: "()".to_owned(),
            calls: Vec::new(),
            unconstrained_inputs: Vec::new(),
            constrains_output: !ens.is_empty(),
            exit_points: 1,
            requires: req.iter().map(|s| (*s).to_owned()).collect(),
            ensures: ens.iter().map(|s| (*s).to_owned()).collect(),
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: hash.to_owned(),
            proof: ProofInfo::default(),
        }
    }

    #[test]
    fn distinguishes_impl_only_from_contract_removed() {
        let old = ContractManifest::new(
            ".",
            vec![
                sample_item("a", &["x > 0"], &["ret > 0"], "111"),
                sample_item("b", &["y > 0"], &[], "222"),
            ],
            0,
            0,
        );
        let mut b_removed = sample_item("b", &[], &[], "222");
        b_removed.status = ContractStatus::Exempt;
        b_removed.exempt = Some(ExemptionInfo {
            reason: "delegated to checked inner helper".to_owned(),
            owner: None,
            expires: None,
        });
        let new = ContractManifest::new(
            ".",
            vec![sample_item("a", &["x > 0"], &["ret > 0"], "999"), b_removed],
            0,
            0,
        );
        let diff = diff_manifests(&old, &new);
        assert!(diff.has_removed_contracts);
        assert_eq!(diff.entries[0].kinds, vec![DiffKind::ImplOnlyChanged]);
        assert!(diff.entries[1].kinds.contains(&DiffKind::ContractRemoved));
        assert!(diff.entries[1].kinds.contains(&DiffKind::ExemptionAdded));
        let md = diff.to_markdown();
        assert!(md.contains("ContractRemoved"));
    }

    #[test]
    fn escapes_markdown_table_pipes_and_newlines() {
        let diff = ManifestDiff {
            schema_version: MANIFEST_SCHEMA_VERSION,
            entries: vec![DiffEntry {
                id: "a|b\nc".to_owned(),
                file: "src/x|y.rs".to_owned(),
                line: 1,
                kinds: vec![DiffKind::ContractAdded],
                summary: "added|ok\nline2".to_owned(),
                old_requires: Vec::new(),
                new_requires: Vec::new(),
                old_ensures: Vec::new(),
                new_ensures: Vec::new(),
            }],
            has_removed_contracts: false,
        };
        let md = diff.to_markdown();
        assert!(md.contains("a\\|b c"));
        assert!(md.contains("src/x\\|y.rs"));
        assert!(md.contains("added\\|ok line2"));
    }

    #[test]
    fn identical_manifests_produce_empty_diff() {
        let m = ContractManifest::new(
            ".",
            vec![sample_item("a", &["x > 0"], &["ret > 0"], "111")],
            0,
            0,
        );
        let diff = diff_manifests(&m, &m);
        assert!(diff.entries.is_empty());
        assert!(!diff.has_removed_contracts);
        assert!(diff
            .to_markdown()
            .contains("No contract or implementation changes detected."));
    }

    #[test]
    fn covers_all_diff_kinds_and_deserializes_without_schema_version() {
        let mut old_pre = sample_item("fn_pre", &["x > 0"], &[], "1");
        old_pre.loop_invariants = vec!["i < n".to_owned()];
        old_pre.spec_refs = vec!["spec::a".to_owned()];

        let mut new_pre = sample_item("fn_pre", &["x > 1"], &[], "1");
        new_pre.loop_invariants = vec!["i <= n".to_owned()];
        new_pre.spec_refs = vec!["spec::b".to_owned()];

        let old_post = sample_item("fn_post", &[], &["ret > 0"], "2");
        let new_post = sample_item("fn_post", &[], &["ret >= 0"], "2");

        let mut old_inv = sample_item("StructInv", &[], &[], "3");
        old_inv.kind = ItemKind::Struct;
        old_inv.status = ContractStatus::Contracted;
        old_inv.invariants = vec!["self.n > 0".to_owned()];
        old_inv.opaque = false;

        let mut new_inv = old_inv.clone();
        new_inv.invariants = vec!["self.n >= 0".to_owned()];
        new_inv.opaque = true;

        let mut old_ex = sample_item("fn_ex", &[], &[], "4");
        old_ex.status = ContractStatus::Exempt;
        old_ex.exempt = Some(ExemptionInfo {
            reason: "legacy reason one".to_owned(),
            owner: None,
            expires: None,
        });

        let mut new_ex = old_ex.clone();
        new_ex.exempt = Some(ExemptionInfo {
            reason: "updated reason two".to_owned(),
            owner: Some("alice".to_owned()),
            expires: None,
        });

        let mut old_ex_rm = sample_item("fn_ex_rm", &[], &[], "5");
        old_ex_rm.status = ContractStatus::Exempt;
        old_ex_rm.exempt = Some(ExemptionInfo {
            reason: "temporary exemption".to_owned(),
            owner: None,
            expires: None,
        });
        let new_ex_rm = sample_item("fn_ex_rm", &["a > 0"], &[], "5");

        let old = ContractManifest::new(
            ".",
            vec![old_pre, old_post, old_inv, old_ex, old_ex_rm],
            0,
            0,
        );
        let added = sample_item("fn_added", &["z > 0"], &[], "6");
        let new = ContractManifest::new(
            ".",
            vec![new_pre, new_post, new_inv, new_ex, new_ex_rm, added],
            0,
            0,
        );

        let diff = diff_manifests(&old, &new);
        assert!(!diff.has_removed_contracts);

        let find = |id: &str| {
            diff.entries
                .iter()
                .find(|e| e.id == id)
                .unwrap_or_else(|| panic!("missing diff entry for {id}"))
        };

        assert_eq!(find("fn_added").kinds, vec![DiffKind::ContractAdded]);
        assert_eq!(
            find("fn_pre").kinds,
            vec![
                DiffKind::PreconditionChanged,
                DiffKind::LoopInvariantChanged,
                DiffKind::SpecRefChanged,
            ]
        );
        assert_eq!(find("fn_post").kinds, vec![DiffKind::PostconditionChanged]);
        assert_eq!(
            find("StructInv").kinds,
            vec![DiffKind::InvariantChanged, DiffKind::OpaqueBoundaryChanged]
        );
        assert_eq!(find("fn_ex").kinds, vec![DiffKind::ExemptionReasonChanged]);
        assert_eq!(
            find("fn_ex_rm").kinds,
            vec![DiffKind::ContractAdded, DiffKind::ExemptionRemoved]
        );

        let raw_no_ver = r#"{
            "entries": [],
            "has_removed_contracts": false
        }"#;
        let parsed: ManifestDiff =
            serde_json::from_str(raw_no_ver).expect("ManifestDiff without schema_version");
        assert_eq!(parsed.schema_version, MANIFEST_SCHEMA_VERSION);
        assert!(parsed.entries.is_empty());
    }

    #[test]
    fn proof_status_diff_emits_with_impl_only_and_skips_new_not_checked() {
        let old_impl = sample_item("fn_impl_and_proof", &["x > 0"], &[], "hash_old");

        let mut new_impl = sample_item("fn_impl_and_proof", &["x > 0"], &[], "hash_new");
        new_impl.proof.status = ProofStatus::Proved;

        let new_unchecked_missing = sample_item("fn_new_unchecked", &[], &[], "hash_1");
        let new_unchecked_contracted =
            sample_item("fn_new_contracted_unchecked", &["x > 0"], &[], "hash_2");
        let mut new_checked_contracted = sample_item("fn_new_proved", &["x > 0"], &[], "hash_3");
        new_checked_contracted.proof.status = ProofStatus::BoundedProved;

        let old = ContractManifest::new(".", vec![old_impl], 0, 0);
        let new = ContractManifest::new(
            ".",
            vec![
                new_impl,
                new_unchecked_missing,
                new_unchecked_contracted,
                new_checked_contracted,
            ],
            0,
            0,
        );

        let diff = diff_manifests(&old, &new);
        let find = |id: &str| diff.entries.iter().find(|e| e.id == id);

        let impl_entry = find("fn_impl_and_proof").expect("impl+proof entry");
        assert_eq!(
            impl_entry.kinds,
            vec![DiffKind::ImplOnlyChanged, DiffKind::ProofStatusChanged]
        );
        assert_eq!(DiffKind::ProofStatusChanged.label(), "ProofStatusChanged");

        assert!(find("fn_new_unchecked").is_none());
        assert_eq!(
            find("fn_new_contracted_unchecked")
                .expect("contracted unchecked entry")
                .kinds,
            vec![DiffKind::ContractAdded]
        );
        assert_eq!(
            find("fn_new_proved").expect("new proved entry").kinds,
            vec![DiffKind::ContractAdded, DiffKind::ProofStatusChanged]
        );
    }
}

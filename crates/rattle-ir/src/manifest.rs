use serde::{Deserialize, Serialize};

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

pub fn validate_schema_version(found: u32, expected: u32, kind: &str) -> Result<(), String> {
    if found == expected {
        Ok(())
    } else {
        Err(format!(
            "unsupported {kind} schema_version {found} (expected {expected})"
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Fn,
    Method,
    TraitMethod,
    Struct,
    Enum,
    Mod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Pub,
    PubCrate,
    PubRestricted,
    Private,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractStatus {
    Contracted,
    Exempt,
    Missing,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofStatus {
    #[default]
    NotChecked,
    Proved,
    BoundedProved,
    Counterexample,
    Inconclusive,
    Vacuous,
    Skipped,
}

impl ProofStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotChecked => "not_checked",
            Self::Proved => "proved",
            Self::BoundedProved => "bounded_proved",
            Self::Counterexample => "counterexample",
            Self::Inconclusive => "inconclusive",
            Self::Vacuous => "vacuous",
            Self::Skipped => "skipped",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProofInfo {
    pub status: ProofStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unwind: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ProofInfo {
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExemptionInfo {
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParamSpec {
    pub name: String,
    pub ty: String,
    #[serde(default)]
    pub is_self: bool,
    #[serde(default)]
    pub is_ref: bool,
    #[serde(default)]
    pub is_mut_ref: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractItem {
    pub id: String,
    pub kind: ItemKind,
    pub visibility: Visibility,
    pub file: String,
    pub line: usize,
    pub signature: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generics: Vec<String>,
    pub status: ContractStatus,
    pub opaque: bool,
    #[serde(default)]
    pub inputs: Vec<ParamSpec>,
    #[serde(default)]
    pub output_ty: String,
    #[serde(default)]
    pub calls: Vec<String>,
    #[serde(default)]
    pub unconstrained_inputs: Vec<String>,
    #[serde(default)]
    pub constrains_output: bool,
    #[serde(default)]
    pub exit_points: usize,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub ensures: Vec<String>,
    #[serde(default)]
    pub invariants: Vec<String>,
    #[serde(default)]
    pub loop_invariants: Vec<String>,
    #[serde(default)]
    pub spec_refs: Vec<String>,
    #[serde(default)]
    pub exempt: Option<ExemptionInfo>,
    pub body_hash: String,
    #[serde(default, skip_serializing_if = "ProofInfo::is_default")]
    pub proof: ProofInfo,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManifestSummary {
    pub total_checked: usize,
    pub contracted: usize,
    pub exempt: usize,
    pub missing: usize,
    pub coverage_pct: f64,
    pub tautology_warnings: usize,
    pub opaque_violations: usize,
    #[serde(default)]
    pub proved: usize,
    #[serde(default)]
    pub bounded_proved: usize,
    #[serde(default)]
    pub counterexamples: usize,
    #[serde(default)]
    pub vacuous: usize,
    #[serde(default)]
    pub proof_skipped: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContractManifest {
    pub schema_version: u32,
    pub workspace_root: String,
    pub items: Vec<ContractItem>,
    pub summary: ManifestSummary,
}

impl ContractManifest {
    #[must_use]
    pub fn new(
        workspace_root: impl Into<String>,
        mut items: Vec<ContractItem>,
        tautology_warnings: usize,
        opaque_violations: usize,
    ) -> Self {
        items.sort_by(|a, b| {
            (&a.id, &a.file, a.line, a.kind).cmp(&(&b.id, &b.file, b.line, b.kind))
        });

        let mut contracted = 0usize;
        let mut exempt = 0usize;
        let mut missing = 0usize;
        let mut proved = 0usize;
        let mut bounded_proved = 0usize;
        let mut counterexamples = 0usize;
        let mut vacuous = 0usize;
        let mut proof_skipped = 0usize;
        for item in &items {
            match item.status {
                ContractStatus::Contracted => contracted += 1,
                ContractStatus::Exempt => exempt += 1,
                ContractStatus::Missing => missing += 1,
                ContractStatus::NotApplicable => {}
            }
            match item.proof.status {
                ProofStatus::Proved => proved += 1,
                ProofStatus::BoundedProved => bounded_proved += 1,
                ProofStatus::Counterexample => counterexamples += 1,
                ProofStatus::Vacuous => vacuous += 1,
                ProofStatus::Skipped => proof_skipped += 1,
                ProofStatus::NotChecked | ProofStatus::Inconclusive => {}
            }
        }
        let total_checked = contracted + exempt + missing;
        let coverage_pct = if total_checked == 0 {
            100.0
        } else {
            let pct = ((contracted + exempt) as f64 / total_checked as f64) * 100.0;
            (pct * 100.0).round() / 100.0
        };

        Self {
            schema_version: MANIFEST_SCHEMA_VERSION,
            workspace_root: workspace_root.into(),
            items,
            summary: ManifestSummary {
                total_checked,
                contracted,
                exempt,
                missing,
                coverage_pct,
                tautology_warnings,
                opaque_violations,
                proved,
                bounded_proved,
                counterexamples,
                vacuous,
                proof_skipped,
            },
        }
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json(input: &str) -> Result<Self, serde_json::Error> {
        let manifest: Self = serde_json::from_str(input)?;
        validate_schema_version(manifest.schema_version, MANIFEST_SCHEMA_VERSION, "manifest")
            .map_err(serde::de::Error::custom)?;
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v0_3_0_manifest_without_generics_deserializes() {
        let json = r#"{
            "schema_version": 1,
            "workspace_root": ".",
            "items": [
                {
                    "id": "demo::withdraw",
                    "kind": "fn",
                    "visibility": "pub",
                    "file": "src/lib.rs",
                    "line": 12,
                    "signature": "pub fn withdraw(amount: u64) -> u64",
                    "status": "contracted",
                    "opaque": false,
                    "inputs": [
                        {
                            "name": "amount",
                            "ty": "u64",
                            "is_self": false,
                            "is_ref": false,
                            "is_mut_ref": false
                        }
                    ],
                    "output_ty": "u64",
                    "calls": [],
                    "unconstrained_inputs": [],
                    "constrains_output": true,
                    "exit_points": 1,
                    "requires": ["amount > 0"],
                    "ensures": ["ret >= 0"],
                    "invariants": [],
                    "loop_invariants": [],
                    "spec_refs": [],
                    "exempt": null,
                    "body_hash": "deadbeef"
                }
            ],
            "summary": {
                "total_checked": 1,
                "contracted": 1,
                "exempt": 0,
                "missing": 0,
                "coverage_pct": 100.0,
                "tautology_warnings": 0,
                "opaque_violations": 0
            }
        }"#;

        let manifest = ContractManifest::from_json(json).expect("v0.3.0 manifest should parse");
        assert_eq!(manifest.schema_version, MANIFEST_SCHEMA_VERSION);
        assert_eq!(manifest.items.len(), 1);
        assert!(manifest.items[0].generics.is_empty());
    }

    #[test]
    fn rejects_unsupported_schema_version() {
        let json = r#"{
            "schema_version": 99,
            "workspace_root": ".",
            "items": [],
            "summary": {
                "total_checked": 0,
                "contracted": 0,
                "exempt": 0,
                "missing": 0,
                "coverage_pct": 100.0,
                "tautology_warnings": 0,
                "opaque_violations": 0
            }
        }"#;

        let err = ContractManifest::from_json(json).expect_err("schema_version 99 must fail");
        let msg = err.to_string();
        assert!(msg.contains("99"));
        assert!(msg.contains("expected 1"));
    }

    #[test]
    fn rejects_empty_json_object() {
        let err = ContractManifest::from_json("{}").expect_err("empty object must fail");
        let msg = err.to_string();
        assert!(msg.contains("schema_version 0"), "{msg}");
    }

    #[test]
    fn minimal_v0_3_0_json_omitting_default_fields_deserializes() {
        let json = r#"{
            "schema_version": 1,
            "workspace_root": ".",
            "items": [
                {
                    "id": "demo::ping",
                    "kind": "fn",
                    "visibility": "pub",
                    "file": "src/lib.rs",
                    "line": 4,
                    "signature": "pub fn ping()",
                    "status": "exempt",
                    "opaque": false,
                    "body_hash": "0000"
                }
            ]
        }"#;
        let manifest = ContractManifest::from_json(json).expect("minimal v0.3.0 JSON should parse");
        assert_eq!(manifest.items.len(), 1);
        let item = &manifest.items[0];
        assert!(item.generics.is_empty());
        assert!(item.inputs.is_empty());
        assert!(item.output_ty.is_empty());
        assert!(item.calls.is_empty());
        assert!(item.unconstrained_inputs.is_empty());
        assert!(!item.constrains_output);
        assert_eq!(item.exit_points, 0);
        assert!(item.requires.is_empty());
        assert!(item.ensures.is_empty());
        assert!(item.invariants.is_empty());
        assert!(item.loop_invariants.is_empty());
        assert!(item.spec_refs.is_empty());
        assert!(item.exempt.is_none());
        assert_eq!(item.proof, ProofInfo::default());
        assert_eq!(item.proof.status, ProofStatus::NotChecked);
        assert_eq!(manifest.summary.total_checked, 0);
        assert_eq!(manifest.summary.proved, 0);
        assert_eq!(manifest.summary.bounded_proved, 0);
        assert_eq!(manifest.summary.counterexamples, 0);
        assert_eq!(manifest.summary.vacuous, 0);
        assert_eq!(manifest.summary.proof_skipped, 0);
    }

    #[test]
    fn default_proof_info_is_omitted_and_non_default_tallies_summary() {
        let base_item = |id: &str, proof: ProofInfo| ContractItem {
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
            output_ty: "()".to_owned(),
            calls: Vec::new(),
            unconstrained_inputs: Vec::new(),
            constrains_output: false,
            exit_points: 1,
            requires: vec!["true".to_owned()],
            ensures: Vec::new(),
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: "abcd".to_owned(),
            proof,
        };

        let unchecked = base_item("demo::unchecked", ProofInfo::default());
        let unchecked_json = serde_json::to_string(&unchecked).expect("serialize unchecked");
        assert!(!unchecked_json.contains("\"proof\""));

        let items = vec![
            unchecked,
            base_item(
                "demo::proved",
                ProofInfo {
                    status: ProofStatus::Proved,
                    backend: Some("kani".to_owned()),
                    backend_version: Some("0.58.0".to_owned()),
                    harness: Some("proof_proved".to_owned()),
                    unwind: Some(4),
                    cache_key: Some("k1".to_owned()),
                    detail: None,
                },
            ),
            base_item(
                "demo::bounded",
                ProofInfo {
                    status: ProofStatus::BoundedProved,
                    ..ProofInfo::default()
                },
            ),
            base_item(
                "demo::cex",
                ProofInfo {
                    status: ProofStatus::Counterexample,
                    detail: Some("assertion failed".to_owned()),
                    ..ProofInfo::default()
                },
            ),
            base_item(
                "demo::vac",
                ProofInfo {
                    status: ProofStatus::Vacuous,
                    ..ProofInfo::default()
                },
            ),
            base_item(
                "demo::skip",
                ProofInfo {
                    status: ProofStatus::Skipped,
                    ..ProofInfo::default()
                },
            ),
            base_item(
                "demo::inc",
                ProofInfo {
                    status: ProofStatus::Inconclusive,
                    ..ProofInfo::default()
                },
            ),
        ];

        let manifest = ContractManifest::new(".", items, 0, 0);
        assert_eq!(manifest.summary.proved, 1);
        assert_eq!(manifest.summary.bounded_proved, 1);
        assert_eq!(manifest.summary.counterexamples, 1);
        assert_eq!(manifest.summary.vacuous, 1);
        assert_eq!(manifest.summary.proof_skipped, 1);
        assert_eq!(ProofStatus::NotChecked.as_str(), "not_checked");
        assert_eq!(ProofStatus::BoundedProved.as_str(), "bounded_proved");

        let pretty = manifest.to_json_pretty().expect("serialize");
        let roundtripped = ContractManifest::from_json(&pretty).expect("roundtrip");
        assert_eq!(manifest, roundtripped);
    }
}

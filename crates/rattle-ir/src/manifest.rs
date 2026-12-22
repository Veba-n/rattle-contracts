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
        for item in &items {
            match item.status {
                ContractStatus::Contracted => contracted += 1,
                ContractStatus::Exempt => exempt += 1,
                ContractStatus::Missing => missing += 1,
                ContractStatus::NotApplicable => {}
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
        assert_eq!(manifest.summary.total_checked, 0);
    }
}

use serde::{Deserialize, Serialize};

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestSummary {
    pub total_checked: usize,
    pub contracted: usize,
    pub exempt: usize,
    pub missing: usize,
    pub coverage_pct: f64,
    pub tautology_warnings: usize,
    pub opaque_violations: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
        serde_json::from_str(input)
    }
}

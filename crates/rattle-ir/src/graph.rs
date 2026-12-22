use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::manifest::{
    ContractItem, ContractManifest, ContractStatus, ItemKind, ParamSpec, ProofStatus,
};

pub const BOUNDARY_MAP_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryFindingKind {
    UncontractedCallee,
    UnconstrainedInput,
    UnconstrainedOutput,
    OpaqueBoundaryEntry,
}

impl BoundaryFindingKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UncontractedCallee => "uncontracted_callee",
            Self::UnconstrainedInput => "unconstrained_input",
            Self::UnconstrainedOutput => "unconstrained_output",
            Self::OpaqueBoundaryEntry => "opaque_boundary_entry",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryNode {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub line: usize,
    pub status: ContractStatus,
    #[serde(default)]
    pub opaque: bool,
    #[serde(default)]
    pub inputs: Vec<ParamSpec>,
    #[serde(default)]
    pub output_ty: String,
    #[serde(default)]
    pub entry_guards: usize,
    #[serde(default)]
    pub exit_guarantees: usize,
    #[serde(default)]
    pub exit_points: usize,
    #[serde(default)]
    pub unconstrained_inputs: Vec<String>,
    #[serde(default)]
    pub constrains_output: bool,
    #[serde(default)]
    pub proof_status: ProofStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoundaryEdge {
    pub caller: String,
    pub callee: String,
    pub callee_resolved: bool,
    pub callee_status: Option<ContractStatus>,
    pub crosses_opaque: bool,
    pub unchecked_boundary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryFinding {
    pub kind: BoundaryFindingKind,
    #[serde(default)]
    pub item_id: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub line: usize,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoundarySummary {
    pub nodes: usize,
    pub edges: usize,
    pub unchecked_edges: usize,
    pub opaque_crossings: usize,
    pub unconstrained_input_items: usize,
    pub unconstrained_output_items: usize,
    #[serde(default)]
    pub proved_nodes: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoundaryMap {
    pub schema_version: u32,
    pub nodes: Vec<BoundaryNode>,
    pub edges: Vec<BoundaryEdge>,
    pub findings: Vec<BoundaryFinding>,
    pub summary: BoundarySummary,
}

fn is_fn_like(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Fn | ItemKind::Method | ItemKind::TraitMethod
    )
}

fn short_name(id: &str) -> &str {
    id.rsplit("::").next().unwrap_or(id)
}

fn module_prefix(id: &str) -> &str {
    id.rsplit_once("::").map_or("", |(prefix, _)| prefix)
}

fn resolve_callee<'a>(
    caller: &ContractItem,
    raw_call: &str,
    by_id: &BTreeMap<&'a str, &'a ContractItem>,
    by_short: &BTreeMap<&'a str, Vec<&'a ContractItem>>,
) -> Option<&'a ContractItem> {
    if let Some(exact) = by_id.get(raw_call) {
        return Some(*exact);
    }
    let callee_short = short_name(raw_call);
    let candidates = by_short.get(callee_short)?;
    if candidates.len() == 1 {
        return Some(candidates[0]);
    }
    // Prefer same-file or same-module match when short names collide.
    if let Some(same_file) = candidates
        .iter()
        .find(|c| c.file == caller.file && c.id != caller.id)
    {
        return Some(*same_file);
    }
    let caller_mod = module_prefix(&caller.id);
    candidates
        .iter()
        .find(|c| module_prefix(&c.id) == caller_mod && c.id != caller.id)
        .copied()
}

/// Builds a deterministic input/output & caller->callee contract boundary map.
#[must_use]
pub fn build_boundary_map(manifest: &ContractManifest) -> BoundaryMap {
    let fn_items: Vec<&ContractItem> = manifest
        .items
        .iter()
        .filter(|i| is_fn_like(i.kind))
        .collect();

    let by_id: BTreeMap<&str, &ContractItem> =
        fn_items.iter().map(|i| (i.id.as_str(), *i)).collect();
    let mut by_short: BTreeMap<&str, Vec<&ContractItem>> = BTreeMap::new();
    for item in &fn_items {
        by_short
            .entry(short_name(&item.id))
            .or_default()
            .push(*item);
    }

    let mut nodes = Vec::with_capacity(fn_items.len());
    let mut edges = Vec::new();
    let mut findings = Vec::new();
    let mut seen_edges = BTreeSet::new();

    let mut unchecked_edges = 0usize;
    let mut opaque_crossings = 0usize;
    let mut unconstrained_input_items = 0usize;
    let mut unconstrained_output_items = 0usize;
    let mut proved_nodes = 0usize;

    for item in &fn_items {
        let entry_guards = item.requires.len() + item.invariants.len();
        let exit_guarantees = item.ensures.len() + item.invariants.len();
        if matches!(
            item.proof.status,
            ProofStatus::Proved | ProofStatus::BoundedProved
        ) {
            proved_nodes += 1;
        }

        if item.status == ContractStatus::Contracted {
            if !item.unconstrained_inputs.is_empty() {
                unconstrained_input_items += 1;
                findings.push(BoundaryFinding {
                    kind: BoundaryFindingKind::UnconstrainedInput,
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    target: None,
                    message: format!(
                        "contracted function `{}` has inputs not referenced in requires/ensures: {}",
                        item.id,
                        item.unconstrained_inputs.join(", ")
                    ),
                });
            }
            let has_non_unit_out = !item.output_ty.is_empty() && item.output_ty != "()";
            if has_non_unit_out && !item.constrains_output {
                unconstrained_output_items += 1;
                findings.push(BoundaryFinding {
                    kind: BoundaryFindingKind::UnconstrainedOutput,
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    target: Some(item.output_ty.clone()),
                    message: format!(
                        "contracted function `{}` returns `{}` without an `#[ensures]` output guarantee",
                        item.id, item.output_ty
                    ),
                });
            }
        }

        nodes.push(BoundaryNode {
            id: item.id.clone(),
            file: item.file.clone(),
            line: item.line,
            status: item.status,
            opaque: item.opaque,
            inputs: item.inputs.clone(),
            output_ty: item.output_ty.clone(),
            entry_guards,
            exit_guarantees,
            exit_points: item.exit_points,
            unconstrained_inputs: item.unconstrained_inputs.clone(),
            constrains_output: item.constrains_output,
            proof_status: item.proof.status,
        });

        for raw_call in &item.calls {
            let resolved = resolve_callee(item, raw_call, &by_id, &by_short);
            let callee_id = resolved.map_or_else(|| raw_call.clone(), |c| c.id.clone());
            if !seen_edges.insert((item.id.clone(), callee_id.clone())) {
                continue;
            }
            let callee_status = resolved.map(|c| c.status);
            let crosses_opaque = resolved.is_some_and(|c| c.opaque && !item.opaque);
            let unchecked_boundary = item.status == ContractStatus::Contracted
                && resolved.is_some_and(|c| c.status == ContractStatus::Missing);

            if unchecked_boundary {
                unchecked_edges += 1;
                findings.push(BoundaryFinding {
                    kind: BoundaryFindingKind::UncontractedCallee,
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    target: Some(callee_id.clone()),
                    message: format!(
                        "contracted function `{}` calls uncontracted `{}`",
                        item.id, callee_id
                    ),
                });
            }
            if crosses_opaque {
                opaque_crossings += 1;
                findings.push(BoundaryFinding {
                    kind: BoundaryFindingKind::OpaqueBoundaryEntry,
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    target: Some(callee_id.clone()),
                    message: format!(
                        "caller `{}` crosses into `#[opaque]` boundary `{}`",
                        item.id, callee_id
                    ),
                });
            }

            edges.push(BoundaryEdge {
                caller: item.id.clone(),
                callee: callee_id,
                callee_resolved: resolved.is_some(),
                callee_status,
                crosses_opaque,
                unchecked_boundary,
            });
        }
    }

    nodes.sort_by(|a, b| a.id.cmp(&b.id));
    edges.sort_by(|a, b| (&a.caller, &a.callee).cmp(&(&b.caller, &b.callee)));

    let summary = BoundarySummary {
        nodes: nodes.len(),
        edges: edges.len(),
        unchecked_edges,
        opaque_crossings,
        unconstrained_input_items,
        unconstrained_output_items,
        proved_nodes,
    };

    BoundaryMap {
        schema_version: BOUNDARY_MAP_SCHEMA_VERSION,
        nodes,
        edges,
        findings,
        summary,
    }
}

fn node_key(id: &str) -> String {
    let mut out = String::with_capacity(id.len() + 9);
    out.push('n');
    for ch in id.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    out.push('_');
    out.push_str(&crate::fnv1a_hex(id)[..6]);
    out
}

fn escape_mermaid(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("#quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' | '\n' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn escape_dot(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' | '\n' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

impl BoundaryMap {
    #[must_use]
    pub fn to_mermaid(&self) -> String {
        let mut out = String::from("flowchart LR\n");
        let mut declared: BTreeSet<String> = BTreeSet::new();
        for node in &self.nodes {
            let key = node_key(&node.id);
            declared.insert(node.id.clone());
            let in_desc = if node.inputs.is_empty() {
                "()".to_owned()
            } else {
                node.inputs
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let out_desc = if node.output_ty.is_empty() {
                "()"
            } else {
                node.output_ty.as_str()
            };
            let tag = match node.status {
                ContractStatus::Contracted => "CONTRACTED",
                ContractStatus::Exempt => "EXEMPT",
                ContractStatus::Missing => "MISSING",
                ContractStatus::NotApplicable => "LOCAL",
            };
            let opq = if node.opaque { " [OPAQUE]" } else { "" };
            let _ = writeln!(
                out,
                "    {key}[\"{}{opq} ({tag})\\nin: {} -> out: {}\\nreq:{} ens:{} exits:{}\"]",
                escape_mermaid(short_name(&node.id)),
                escape_mermaid(&in_desc),
                escape_mermaid(out_desc),
                node.entry_guards,
                node.exit_guarantees,
                node.exit_points,
            );
        }
        for edge in &self.edges {
            if !edge.callee_resolved {
                continue;
            }
            let from = node_key(&edge.caller);
            let to = node_key(&edge.callee);
            if edge.unchecked_boundary {
                let _ = writeln!(out, "    {from} -. \"UNCHECKED\" .-> {to}");
            } else if edge.crosses_opaque {
                let _ = writeln!(out, "    {from} ==>|\"OPAQUE\"| {to}");
            } else {
                let _ = writeln!(out, "    {from} --> {to}");
            }
        }
        let _ = declared;
        out
    }

    #[must_use]
    pub fn to_dot(&self) -> String {
        let mut out =
            String::from("digraph rattle_boundaries {\n    rankdir=LR;\n    node [shape=box];\n");
        for node in &self.nodes {
            let color = match node.status {
                ContractStatus::Contracted => "darkgreen",
                ContractStatus::Exempt => "gray40",
                ContractStatus::Missing => "crimson",
                ContractStatus::NotApplicable => "steelblue",
            };
            let _ = writeln!(
                out,
                "    \"{}\" [label=\"{}\\nreq:{} ens:{} exits:{}\", color={}];",
                escape_dot(&node.id),
                escape_dot(short_name(&node.id)),
                node.entry_guards,
                node.exit_guarantees,
                node.exit_points,
                color,
            );
        }
        for edge in &self.edges {
            if !edge.callee_resolved {
                continue;
            }
            let style = if edge.unchecked_boundary {
                " [style=dashed, color=crimson, label=\"unchecked\"]"
            } else if edge.crosses_opaque {
                " [penwidth=2, label=\"opaque\"]"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "    \"{}\" -> \"{}\"{style};",
                escape_dot(&edge.caller),
                escape_dot(&edge.callee)
            );
        }
        out.push_str("}\n");
        out
    }

    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = String::from("Rattle Boundary Map\n");
        for node in &self.nodes {
            let _ = writeln!(
                out,
                "- {} ({}:{}: req={} ens={} exits={} out={})",
                node.id,
                node.file,
                node.line,
                node.entry_guards,
                node.exit_guarantees,
                node.exit_points,
                if node.output_ty.is_empty() {
                    "()"
                } else {
                    node.output_ty.as_str()
                }
            );
        }
        for f in &self.findings {
            let _ = writeln!(out, "  [{}] {}: {}", f.kind.as_str(), f.item_id, f.message);
        }
        let _ = writeln!(
            out,
            "summary: nodes={} edges={} unchecked_edges={} opaque_crossings={} unconstrained_inputs={} unconstrained_outputs={}",
            self.summary.nodes,
            self.summary.edges,
            self.summary.unchecked_edges,
            self.summary.opaque_crossings,
            self.summary.unconstrained_input_items,
            self.summary.unconstrained_output_items,
        );
        out
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{ProofInfo, Visibility};

    #[test]
    fn maps_unchecked_edges_opaque_crossings_and_io_gaps() {
        let caller = ContractItem {
            id: "app::outer".to_owned(),
            kind: ItemKind::Fn,
            visibility: Visibility::Pub,
            file: "src/app.rs".to_owned(),
            line: 5,
            signature: "pub fn outer(x: u32, unused: u32) -> u32".to_owned(),
            generics: Vec::new(),
            status: ContractStatus::Contracted,
            opaque: false,
            inputs: vec![
                ParamSpec {
                    name: "x".to_owned(),
                    ty: "u32".to_owned(),
                    is_self: false,
                    is_ref: false,
                    is_mut_ref: false,
                },
                ParamSpec {
                    name: "unused".to_owned(),
                    ty: "u32".to_owned(),
                    is_self: false,
                    is_ref: false,
                    is_mut_ref: false,
                },
            ],
            output_ty: "u32".to_owned(),
            calls: vec!["uncontracted".to_owned(), "secret_op".to_owned()],
            unconstrained_inputs: vec!["unused".to_owned()],
            constrains_output: false,
            exit_points: 2,
            requires: vec!["x > 0".to_owned()],
            ensures: Vec::new(),
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: "aaa".to_owned(),
            proof: ProofInfo {
                status: ProofStatus::Proved,
                ..ProofInfo::default()
            },
        };
        let uncontracted = ContractItem {
            id: "app::uncontracted".to_owned(),
            kind: ItemKind::Fn,
            visibility: Visibility::Pub,
            file: "src/app.rs".to_owned(),
            line: 15,
            signature: "pub fn uncontracted() -> u32".to_owned(),
            generics: Vec::new(),
            status: ContractStatus::Missing,
            opaque: false,
            inputs: Vec::new(),
            output_ty: "u32".to_owned(),
            calls: Vec::new(),
            unconstrained_inputs: Vec::new(),
            constrains_output: false,
            exit_points: 1,
            requires: Vec::new(),
            ensures: Vec::new(),
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: "bbb".to_owned(),
            proof: ProofInfo::default(),
        };
        let secret = ContractItem {
            id: "core::secret_op".to_owned(),
            kind: ItemKind::Fn,
            visibility: Visibility::Pub,
            file: "src/core.rs".to_owned(),
            line: 3,
            signature: "pub fn secret_op() -> u32".to_owned(),
            generics: Vec::new(),
            status: ContractStatus::Contracted,
            opaque: true,
            inputs: Vec::new(),
            output_ty: "u32".to_owned(),
            calls: Vec::new(),
            unconstrained_inputs: Vec::new(),
            constrains_output: true,
            exit_points: 1,
            requires: Vec::new(),
            ensures: vec!["ret > 0".to_owned()],
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: "ccc".to_owned(),
            proof: ProofInfo {
                status: ProofStatus::BoundedProved,
                ..ProofInfo::default()
            },
        };

        let manifest = ContractManifest::new(".", vec![caller, uncontracted, secret], 0, 0);
        let map = build_boundary_map(&manifest);
        assert_eq!(map.summary.nodes, 3);
        assert_eq!(map.summary.unchecked_edges, 1);
        assert_eq!(map.summary.opaque_crossings, 1);
        assert_eq!(map.summary.unconstrained_input_items, 1);
        assert_eq!(map.summary.unconstrained_output_items, 1);
        assert_eq!(map.summary.proved_nodes, 2);
        let json = map.to_json_pretty().expect("serialize boundary map");
        let roundtripped: BoundaryMap =
            serde_json::from_str(&json).expect("roundtrip boundary map");
        assert_eq!(roundtripped, map);
        assert_eq!(roundtripped.summary.proved_nodes, 2);
        assert_eq!(
            roundtripped
                .nodes
                .iter()
                .find(|n| n.id == "app::outer")
                .expect("outer node")
                .proof_status,
            ProofStatus::Proved
        );
        assert_eq!(
            roundtripped
                .nodes
                .iter()
                .find(|n| n.id == "core::secret_op")
                .expect("secret node")
                .proof_status,
            ProofStatus::BoundedProved
        );
        let mm = map.to_mermaid();
        assert!(mm.contains("flowchart LR"));
        assert!(mm.contains("UNCHECKED"));
        assert!(mm.contains("OPAQUE"));
        let dot = map.to_dot();
        assert!(dot.contains("digraph rattle_boundaries"));
    }

    #[test]
    fn escapes_mermaid_and_dot_control_chars() {
        let evil = ContractItem {
            id: "mod::fn\"<script>\nend".to_owned(),
            kind: ItemKind::Fn,
            visibility: Visibility::Pub,
            file: "src/lib.rs".to_owned(),
            line: 1,
            signature: "pub fn evil()".to_owned(),
            generics: Vec::new(),
            status: ContractStatus::Contracted,
            opaque: false,
            inputs: Vec::new(),
            output_ty: "Result<\"A\", B>".to_owned(),
            calls: Vec::new(),
            unconstrained_inputs: Vec::new(),
            constrains_output: true,
            exit_points: 1,
            requires: Vec::new(),
            ensures: vec!["true".to_owned()],
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: "000".to_owned(),
            proof: ProofInfo::default(),
        };
        let map = build_boundary_map(&ContractManifest::new(".", vec![evil], 0, 0));
        let mm = map.to_mermaid();
        assert!(!mm.contains("<script>"));
        assert!(mm.contains("#quot;"));
        assert!(mm.contains("&lt;script&gt;"));
        let dot = map.to_dot();
        assert!(dot.contains("\\\""));
    }
}

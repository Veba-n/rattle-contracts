use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use proc_macro2::{Span, TokenStream};
use quote::ToTokens;
use rattle_ir::{
    ContractItem, ContractManifest, ContractStatus, ExemptionInfo, ItemKind, ParamSpec, ProofInfo,
    Visibility, fnv1a_hex,
};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, FnArg, ImplItemFn, ItemEnum, ItemFn, ItemImpl, ItemMod, ItemStruct,
    TraitItemFn,
};

use crate::config::{MAX_SOURCE_BYTES, RattleConfig, Scope, read_to_string_bounded};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub severity: Severity,
    pub rule: String,
    pub item_id: String,
    pub file: String,
    pub line: usize,
    pub message: String,
    pub baseline_eligible: bool,
}

pub struct ScanOutput {
    pub manifest: ContractManifest,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn scan_workspace(
    root: &Path,
    config: &RattleConfig,
    scope_override: Option<Scope>,
    changed_files: Option<&BTreeSet<String>>,
) -> Result<ScanOutput, String> {
    let include_set = build_globset(&config.paths.include)?;
    let exclude_set = build_globset(&config.paths.exclude)?;
    let effective_scope = scope_override.unwrap_or(config.policy.default_scope);
    let today = current_iso_date();

    let mut items = Vec::new();
    let mut diagnostics = Vec::new();
    let mut tautology_warnings = 0usize;
    let mut opaque_violations = 0usize;
    let mut trait_contracts: TraitContractMap = std::collections::BTreeMap::new();
    let mut trait_impls: Vec<TraitImplRecord> = Vec::new();

    let canon_root = std::fs::canonicalize(root).ok();
    let mut files = Vec::new();
    for entry in WalkBuilder::new(root).standard_filters(true).build() {
        let entry = entry.map_err(|e| format!("walk error: {e}"))?;
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let rel = strip_root_prefix(path, root, canon_root.as_deref());
        if !include_set.is_match(&rel) || exclude_set.is_match(&rel) {
            continue;
        }
        if let Some(filter) = changed_files
            && !filter.contains(&rel)
        {
            continue;
        }
        files.push((rel, path.to_path_buf()));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut parsed_files = Vec::with_capacity(files.len());
    for (rel, full_path) in files {
        let src = read_to_string_bounded(&full_path, MAX_SOURCE_BYTES)
            .map_err(|e| format!("failed reading {rel}: {e}"))?;
        let file = syn::parse_file(&src).map_err(|e| format!("failed parsing {rel}: {e}"))?;
        parsed_files.push((rel, file));
    }

    let mod_contexts = propagate_out_of_line_mod_contexts(&parsed_files);

    for (rel, file) in parsed_files {
        let ctx = mod_contexts.get(&rel).copied().unwrap_or_default();
        let mod_stem = mod_stem_from_rel(&rel);
        let mut visitor = FileScanner {
            file: rel,
            config,
            scope: effective_scope,
            today: &today,
            mod_stack: vec![mod_stem],
            impl_target: None,
            impl_trait: None,
            impl_generics: Vec::new(),
            current_trait: None,
            trait_generics: Vec::new(),
            in_spec_mod: ctx.in_spec,
            opaque_depth: usize::from(ctx.is_opaque),
            items: &mut items,
            diagnostics: &mut diagnostics,
            tautology_warnings: &mut tautology_warnings,
            opaque_violations: &mut opaque_violations,
            trait_contracts: &mut trait_contracts,
            trait_impls: &mut trait_impls,
        };
        visitor.visit_file(&file);
    }

    // Phase 3 LSP advisory: verify impl methods do not weaken trait postconditions or strengthen preconditions.
    for rec in trait_impls {
        let TraitImplRecord {
            trait_name,
            method_name,
            id,
            file,
            line,
            requires: impl_reqs,
            ensures: impl_enss,
        } = rec;
        if let Some(candidates) = trait_contracts.get(&(trait_name.clone(), method_name.clone()))
            && candidates.len() == 1
        {
            let (trait_reqs, trait_enss) = &candidates[0];
            for ens in trait_enss {
                if !impl_enss.contains(ens) {
                    diagnostics.push(Diagnostic {
                        severity: Severity::Warning,
                        rule: "trait_contract_weakened".to_owned(),
                        item_id: id.clone(),
                        file: file.clone(),
                        line,
                        message: format!(
                            "impl `{id}` omits postcondition `{ens}` declared on `{trait_name}::{method_name}` (LSP check)"
                        ),
                        baseline_eligible: false,
                    });
                }
            }
            for req in impl_reqs {
                if !trait_reqs.contains(&req) {
                    diagnostics.push(Diagnostic {
                        severity: Severity::Warning,
                        rule: "trait_precondition_strengthened".to_owned(),
                        item_id: id.clone(),
                        file: file.clone(),
                        line,
                        message: format!(
                            "impl `{id}` adds precondition `{req}` not declared on `{trait_name}::{method_name}` (LSP check)"
                        ),
                        baseline_eligible: false,
                    });
                }
            }
        }
    }

    let manifest = ContractManifest::new(".", items, tautology_warnings, opaque_violations);
    Ok(ScanOutput {
        manifest,
        diagnostics,
    })
}

fn build_globset(patterns: &[String]) -> Result<GlobSet, String> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        let g = Glob::new(p).map_err(|e| format!("invalid glob `{p}`: {e}"))?;
        b.add(g);
    }
    b.build()
        .map_err(|e| format!("failed building globset: {e}"))
}

struct ParsedAttrs {
    requires: Vec<String>,
    ensures: Vec<String>,
    invariants: Vec<String>,
    spec_refs: Vec<String>,
    exempt: Option<ExemptionInfo>,
    is_opaque: bool,
    is_spec: bool,
    is_spec_fn: bool,
    raw_clauses: Vec<(String, TokenStream, usize)>,
}

struct FnRecord<'a> {
    kind: ItemKind,
    name: &'a str,
    vis: Visibility,
    line: usize,
    sig: &'a syn::Signature,
    block: &'a syn::Block,
    attrs: &'a [Attribute],
    loop_invs: Vec<String>,
    spec_fn_item: Option<&'a ItemFn>,
}

type TraitContractMap =
    std::collections::BTreeMap<(String, String), Vec<(Vec<String>, Vec<String>)>>;

struct TraitImplRecord {
    trait_name: String,
    method_name: String,
    id: String,
    file: String,
    line: usize,
    requires: Vec<String>,
    ensures: Vec<String>,
}

struct FileScanner<'a> {
    file: String,
    config: &'a RattleConfig,
    scope: Scope,
    today: &'a str,
    mod_stack: Vec<String>,
    impl_target: Option<String>,
    impl_trait: Option<String>,
    impl_generics: Vec<String>,
    current_trait: Option<String>,
    trait_generics: Vec<String>,
    in_spec_mod: bool,
    opaque_depth: usize,
    items: &'a mut Vec<ContractItem>,
    diagnostics: &'a mut Vec<Diagnostic>,
    tautology_warnings: &'a mut usize,
    opaque_violations: &'a mut usize,
    trait_contracts: &'a mut TraitContractMap,
    trait_impls: &'a mut Vec<TraitImplRecord>,
}

impl FileScanner<'_> {
    fn qualify(&self, name: &str) -> String {
        let mut parts = self.mod_stack.clone();
        if let Some(ref ty) = self.impl_target {
            parts.push(ty.clone());
        }
        parts.push(name.to_owned());
        parts.join("::")
    }

    fn requires_contract(&self, vis: Visibility) -> bool {
        if self.in_spec_mod {
            return false;
        }
        match self.scope {
            Scope::Pub => vis == Visibility::Pub,
            Scope::PubCrate => matches!(vis, Visibility::Pub | Visibility::PubCrate),
            Scope::All => true,
        }
    }

    fn parse_attrs(&mut self, attrs: &[Attribute]) -> ParsedAttrs {
        let mut out = ParsedAttrs {
            requires: Vec::new(),
            ensures: Vec::new(),
            invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            is_opaque: false,
            is_spec: false,
            is_spec_fn: false,
            raw_clauses: Vec::new(),
        };
        for attr in attrs {
            self.collect_single_attr(attr, &mut out);
        }
        out
    }

    fn collect_single_attr(&mut self, attr: &Attribute, out: &mut ParsedAttrs) {
        let line = span_line(attr.span());
        collect_meta(&attr.meta, line, out, Some(self.config), 0);
    }

    fn audit_exempt(&mut self, id: &str, line: usize, ex: &ExemptionInfo) {
        let trimmed = ex.reason.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.len() < self.config.policy.require_exempt_reason_min_len {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                rule: "exempt_reason_too_short".to_owned(),
                item_id: id.to_owned(),
                file: self.file.clone(),
                line,
                message: format!(
                    "exemption reason `{trimmed}` is shorter than minimum {} chars",
                    self.config.policy.require_exempt_reason_min_len
                ),
                baseline_eligible: false,
            });
        }
        for banned in &self.config.policy.banned_exempt_reasons {
            let b = banned.to_ascii_lowercase();
            let is_match = lower == b
                || lower
                    .split(|c: char| !c.is_alphanumeric() && c != '/')
                    .any(|tok| tok == b);
            if is_match {
                self.diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "exempt_reason_generic".to_owned(),
                    item_id: id.to_owned(),
                    file: self.file.clone(),
                    line,
                    message: format!(
                        "exemption reason `{trimmed}` contains banned generic placeholder `{banned}`"
                    ),
                    baseline_eligible: false,
                });
                break;
            }
        }
        if self.config.policy.require_exempt_owner
            && ex.owner.as_deref().is_none_or(|o| o.trim().is_empty())
        {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                rule: "exempt_missing_owner".to_owned(),
                item_id: id.to_owned(),
                file: self.file.clone(),
                line,
                message: "policy requires `owner = \"...\"` on `#[exempt]`".to_owned(),
                baseline_eligible: false,
            });
        }
        if self.config.policy.enforce_exempt_expiry
            && let Some(ref exp) = ex.expires
        {
            if !is_valid_iso_date(exp) {
                self.diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "exempt_invalid_date".to_owned(),
                    item_id: id.to_owned(),
                    file: self.file.clone(),
                    line,
                    message: format!("invalid `expires` date `{exp}` (expected valid YYYY-MM-DD)"),
                    baseline_eligible: false,
                });
            } else if exp.as_str() < self.today {
                self.diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "exempt_expired".to_owned(),
                    item_id: id.to_owned(),
                    file: self.file.clone(),
                    line,
                    message: format!("exemption expired on {exp} (today UTC: {})", self.today),
                    baseline_eligible: false,
                });
            }
        }
    }

    fn audit_clauses(&mut self, id: &str, raw_clauses: &[(String, TokenStream, usize)]) {
        for (kind, ts, line) in raw_clauses {
            let rendered = normalize_ws(&ts.to_string());
            if self.config.policy.warn_tautology && is_tautology(&rendered) {
                *self.tautology_warnings += 1;
                self.diagnostics.push(Diagnostic {
                    severity: if self.config.policy.deny_tautology {
                        Severity::Error
                    } else {
                        Severity::Warning
                    },
                    rule: "tautology".to_owned(),
                    item_id: id.to_owned(),
                    file: self.file.clone(),
                    line: *line,
                    message: format!("trivial/tautological {kind} clause `{rendered}`"),
                    baseline_eligible: false,
                });
            }
            // Syntactic purity check on contract expressions.
            if let Ok(expr) = syn::parse2::<Expr>(ts.clone()) {
                let mut pc = PurityChecker::new(self.config);
                pc.visit_expr(&expr);
                for issue in pc.issues {
                    self.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        rule: "impure_contract".to_owned(),
                        item_id: id.to_owned(),
                        file: self.file.clone(),
                        line: *line,
                        message: format!("potentially impure {kind} expression: {issue}"),
                        baseline_eligible: false,
                    });
                }
            }
        }
    }

    fn audit_spec_fn(&mut self, id: &str, item: &ItemFn, line: usize) {
        const INTERIOR_MUT_TYPES: &[&str] = &[
            "Cell",
            "RefCell",
            "UnsafeCell",
            "Mutex",
            "RwLock",
            "AtomicBool",
            "AtomicUsize",
            "AtomicIsize",
            "AtomicU32",
            "AtomicU64",
            "AtomicI32",
            "AtomicI64",
            "AtomicPtr",
        ];
        for input in &item.sig.inputs {
            if let FnArg::Receiver(r) = input
                && r.reference.is_some()
                && r.mutability.is_some()
            {
                self.diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "impure_spec_fn".to_owned(),
                    item_id: id.to_owned(),
                    file: self.file.clone(),
                    line,
                    message: "`#[spec_fn]` cannot take `&mut self`".to_owned(),
                    baseline_eligible: false,
                });
            }
            if let FnArg::Typed(pt) = input {
                let ty_str = pt.ty.to_token_stream().to_string();
                for forbidden in INTERIOR_MUT_TYPES {
                    if ty_str
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|tok| tok == *forbidden)
                    {
                        self.diagnostics.push(Diagnostic {
                            severity: Severity::Error,
                            rule: "impure_spec_fn".to_owned(),
                            item_id: id.to_owned(),
                            file: self.file.clone(),
                            line,
                            message: format!(
                                "`#[spec_fn]` parameter uses interior-mutability type `{forbidden}`"
                            ),
                            baseline_eligible: false,
                        });
                        break;
                    }
                }
            }
        }
        let mut pc = PurityChecker::new(self.config);
        pc.visit_block(&item.block);
        for issue in pc.issues {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                rule: "impure_spec_fn".to_owned(),
                item_id: id.to_owned(),
                file: self.file.clone(),
                line,
                message: format!("potentially impure `#[spec_fn]`: {issue}"),
                baseline_eligible: false,
            });
        }
    }

    fn record_fn_like(&mut self, input: FnRecord<'_>) {
        let FnRecord {
            kind,
            name,
            vis,
            line,
            sig,
            block,
            attrs,
            loop_invs,
            spec_fn_item,
        } = input;
        let id = self.qualify(name);
        let sig_str = sig.to_token_stream().to_string();
        let body_str = block.to_token_stream().to_string();
        let parsed = self.parse_attrs(attrs);
        if let Some(ref trait_name) = self.impl_trait {
            self.trait_impls.push(TraitImplRecord {
                trait_name: trait_name.clone(),
                method_name: name.to_owned(),
                id: id.clone(),
                file: self.file.clone(),
                line,
                requires: parsed.requires.clone(),
                ensures: parsed.ensures.clone(),
            });
        }
        let has_contract = !parsed.requires.is_empty()
            || !parsed.ensures.is_empty()
            || !parsed.invariants.is_empty()
            || !loop_invs.is_empty();

        if parsed.is_spec_fn
            && let Some(item_fn) = spec_fn_item
        {
            self.audit_spec_fn(&id, item_fn, line);
        }

        self.audit_clauses(&id, &parsed.raw_clauses);
        self.audit_duplicate_clauses(&id, line, &parsed.requires, "requires");
        self.audit_duplicate_clauses(&id, line, &parsed.ensures, "ensures");
        if let Some(ref ex) = parsed.exempt {
            self.audit_exempt(&id, line, ex);
        }

        let inputs = extract_inputs(sig);
        let output_ty = extract_output_ty(&sig.output);
        let (calls, exit_points) = collect_calls_and_exits(block);
        let unconstrained_inputs = if has_contract {
            compute_unconstrained_inputs(&inputs, &parsed.raw_clauses)
        } else {
            Vec::new()
        };
        let constrains_output = output_ty == "()" || !parsed.ensures.is_empty();

        let must_check = !parsed.is_spec_fn && self.requires_contract(vis);
        let status = if has_contract {
            ContractStatus::Contracted
        } else if parsed.exempt.is_some() {
            ContractStatus::Exempt
        } else if must_check {
            self.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                rule: "missing_contract".to_owned(),
                item_id: id.clone(),
                file: self.file.clone(),
                line,
                message: format!(
                    "function `{id}` lacks contract (`#[requires]`/`#[ensures]`/`#[contract]`) or justified `#[exempt(reason = \"...\")]`"
                ),
                baseline_eligible: true,
            });
            ContractStatus::Missing
        } else {
            ContractStatus::NotApplicable
        };

        let mut generics = if kind == ItemKind::Method {
            self.impl_generics.clone()
        } else {
            Vec::new()
        };
        for g in extract_type_param_names(&sig.generics) {
            if !generics.contains(&g) {
                generics.push(g);
            }
        }

        self.items.push(ContractItem {
            id,
            kind,
            visibility: vis,
            file: self.file.clone(),
            line,
            signature: normalize_ws(&sig_str),
            status,
            opaque: parsed.is_opaque || self.opaque_depth > 0,
            generics,
            inputs,
            output_ty,
            calls,
            unconstrained_inputs,
            constrains_output,
            exit_points,
            requires: parsed.requires,
            ensures: parsed.ensures,
            invariants: parsed.invariants,
            loop_invariants: loop_invs,
            spec_refs: parsed.spec_refs,
            exempt: parsed.exempt,
            body_hash: fnv1a_hex(&normalize_ws(&body_str)),
            proof: ProofInfo::default(),
        });
    }

    fn audit_duplicate_clauses(&mut self, id: &str, line: usize, clauses: &[String], kind: &str) {
        let mut seen = BTreeSet::new();
        for c in clauses {
            if !seen.insert(c.as_str()) {
                self.diagnostics.push(Diagnostic {
                    severity: Severity::Warning,
                    rule: "duplicate_clause".to_owned(),
                    item_id: id.to_owned(),
                    file: self.file.clone(),
                    line,
                    message: format!("duplicate {kind} clause `{c}`"),
                    baseline_eligible: false,
                });
            }
        }
    }
}

impl<'ast> Visit<'ast> for FileScanner<'_> {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        let parsed = self.parse_attrs(&node.attrs);
        let prev_spec = self.in_spec_mod;
        if parsed.is_spec {
            self.in_spec_mod = true;
        }
        if parsed.is_opaque {
            self.opaque_depth += 1;
        }
        self.mod_stack.push(node.ident.to_string());
        visit::visit_item_mod(self, node);
        self.mod_stack.pop();
        if parsed.is_opaque {
            self.opaque_depth -= 1;
        }
        self.in_spec_mod = prev_spec;
    }

    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        if self.opaque_depth > 0 && matches!(node.vis, syn::Visibility::Public(_)) {
            let mod_id = self.mod_stack.join("::");
            let tree_str = normalize_ws(&node.tree.to_token_stream().to_string());
            let leaks_internal = tree_str
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|seg| matches!(seg, "internal" | "raw") || seg.starts_with("internal_"));
            if leaks_internal {
                *self.opaque_violations += 1;
                self.diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "opaque_leak".to_owned(),
                    item_id: mod_id.clone(),
                    file: self.file.clone(),
                    line: span_line(node.span()),
                    message: format!(
                        "`#[opaque]` module `{mod_id}` publicly re-exports internal symbol `{tree_str}`"
                    ),
                    baseline_eligible: false,
                });
            }
        }
        visit::visit_item_use(self, node);
    }

    fn visit_item_struct(&mut self, node: &'ast ItemStruct) {
        let parsed = self.parse_attrs(&node.attrs);
        let id = self.qualify(&node.ident.to_string());
        let is_opaque = parsed.is_opaque || self.opaque_depth > 0;
        let vis = map_vis(&node.vis);
        if is_opaque && vis == Visibility::Pub {
            for field in &node.fields {
                if matches!(field.vis, syn::Visibility::Public(_)) {
                    let fname = field
                        .ident
                        .as_ref()
                        .map_or_else(|| "<tuple>".to_owned(), ToString::to_string);
                    *self.opaque_violations += 1;
                    self.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        rule: "opaque_field_leak".to_owned(),
                        item_id: id.clone(),
                        file: self.file.clone(),
                        line: span_line(field.span()),
                        message: format!(
                            "`#[opaque]` struct `{id}` exposes public field `{fname}`"
                        ),
                        baseline_eligible: false,
                    });
                }
            }
        }
        self.audit_clauses(&id, &parsed.raw_clauses);
        if !parsed.invariants.is_empty() || is_opaque {
            self.items.push(ContractItem {
                id,
                kind: ItemKind::Struct,
                visibility: vis,
                file: self.file.clone(),
                line: span_line(node.span()),
                signature: format!("struct {}", node.ident),
                status: if !parsed.invariants.is_empty() {
                    ContractStatus::Contracted
                } else {
                    ContractStatus::NotApplicable
                },
                opaque: is_opaque,
                generics: extract_type_param_names(&node.generics),
                inputs: Vec::new(),
                output_ty: String::new(),
                calls: Vec::new(),
                unconstrained_inputs: Vec::new(),
                constrains_output: false,
                exit_points: 0,
                requires: Vec::new(),
                ensures: Vec::new(),
                invariants: parsed.invariants,
                loop_invariants: Vec::new(),
                spec_refs: parsed.spec_refs,
                exempt: parsed.exempt,
                body_hash: fnv1a_hex(&normalize_ws(&node.to_token_stream().to_string())),
                proof: ProofInfo::default(),
            });
        }
    }

    fn visit_item_enum(&mut self, node: &'ast ItemEnum) {
        let parsed = self.parse_attrs(&node.attrs);
        let id = self.qualify(&node.ident.to_string());
        self.audit_clauses(&id, &parsed.raw_clauses);
        if !parsed.invariants.is_empty() || parsed.is_opaque {
            self.items.push(ContractItem {
                id,
                kind: ItemKind::Enum,
                visibility: map_vis(&node.vis),
                file: self.file.clone(),
                line: span_line(node.span()),
                signature: format!("enum {}", node.ident),
                status: if !parsed.invariants.is_empty() {
                    ContractStatus::Contracted
                } else {
                    ContractStatus::NotApplicable
                },
                opaque: parsed.is_opaque || self.opaque_depth > 0,
                generics: extract_type_param_names(&node.generics),
                inputs: Vec::new(),
                output_ty: String::new(),
                calls: Vec::new(),
                unconstrained_inputs: Vec::new(),
                constrains_output: false,
                exit_points: 0,
                requires: Vec::new(),
                ensures: Vec::new(),
                invariants: parsed.invariants,
                loop_invariants: Vec::new(),
                spec_refs: parsed.spec_refs,
                exempt: parsed.exempt,
                body_hash: fnv1a_hex(&normalize_ws(&node.to_token_stream().to_string())),
                proof: ProofInfo::default(),
            });
        }
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        let prev = self.current_trait.clone();
        let prev_generics = std::mem::replace(
            &mut self.trait_generics,
            extract_type_param_names(&node.generics),
        );
        self.current_trait = Some(node.ident.to_string());
        visit::visit_item_trait(self, node);
        self.current_trait = prev;
        self.trait_generics = prev_generics;
    }

    fn visit_item_impl(&mut self, node: &'ast ItemImpl) {
        let prev_target = self.impl_target.clone();
        let prev_trait = self.impl_trait.clone();
        let prev_generics = std::mem::replace(
            &mut self.impl_generics,
            extract_type_param_names(&node.generics),
        );
        self.impl_target = Some(normalize_ws(&node.self_ty.to_token_stream().to_string()));
        self.impl_trait = node
            .trait_
            .as_ref()
            .and_then(|(_, path, _)| path.segments.last().map(|s| s.ident.to_string()));
        visit::visit_item_impl(self, node);
        self.impl_target = prev_target;
        self.impl_trait = prev_trait;
        self.impl_generics = prev_generics;
    }

    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        let loop_invs = collect_loop_invariants(&node.block);
        let vis = map_vis(&node.vis);
        let name = node.sig.ident.to_string();
        self.record_fn_like(FnRecord {
            kind: ItemKind::Fn,
            name: &name,
            vis,
            line: span_line(node.sig.span()),
            sig: &node.sig,
            block: &node.block,
            attrs: &node.attrs,
            loop_invs,
            spec_fn_item: Some(node),
        });
    }

    fn visit_impl_item_fn(&mut self, node: &'ast ImplItemFn) {
        let loop_invs = collect_loop_invariants(&node.block);
        let vis = map_vis(&node.vis);
        let name = node.sig.ident.to_string();
        let synthetic = ItemFn {
            attrs: node.attrs.clone(),
            vis: node.vis.clone(),
            sig: node.sig.clone(),
            block: Box::new(node.block.clone()),
        };
        self.record_fn_like(FnRecord {
            kind: ItemKind::Method,
            name: &name,
            vis,
            line: span_line(node.sig.span()),
            sig: &node.sig,
            block: &node.block,
            attrs: &node.attrs,
            loop_invs,
            spec_fn_item: Some(&synthetic),
        });
    }

    fn visit_trait_item_fn(&mut self, node: &'ast TraitItemFn) {
        let parsed = self.parse_attrs(&node.attrs);
        if parsed.requires.is_empty() && parsed.ensures.is_empty() && parsed.invariants.is_empty() {
            return;
        }
        if let Some(ref trait_name) = self.current_trait {
            self.trait_contracts
                .entry((trait_name.clone(), node.sig.ident.to_string()))
                .or_default()
                .push((parsed.requires.clone(), parsed.ensures.clone()));
        }
        let id = self.qualify(&node.sig.ident.to_string());
        self.audit_clauses(&id, &parsed.raw_clauses);
        let inputs = extract_inputs(&node.sig);
        let output_ty = extract_output_ty(&node.sig.output);
        let unconstrained_inputs = compute_unconstrained_inputs(&inputs, &parsed.raw_clauses);
        let constrains_output = output_ty == "()" || !parsed.ensures.is_empty();
        let mut generics = self.trait_generics.clone();
        for g in extract_type_param_names(&node.sig.generics) {
            if !generics.contains(&g) {
                generics.push(g);
            }
        }
        self.items.push(ContractItem {
            id,
            kind: ItemKind::TraitMethod,
            visibility: Visibility::Pub,
            file: self.file.clone(),
            line: span_line(node.sig.span()),
            signature: normalize_ws(&node.sig.to_token_stream().to_string()),
            status: ContractStatus::Contracted,
            opaque: parsed.is_opaque || self.opaque_depth > 0,
            generics,
            inputs,
            output_ty,
            calls: Vec::new(),
            unconstrained_inputs,
            constrains_output,
            exit_points: 0,
            requires: parsed.requires,
            ensures: parsed.ensures,
            invariants: parsed.invariants,
            loop_invariants: Vec::new(),
            spec_refs: parsed.spec_refs,
            exempt: parsed.exempt,
            body_hash: fnv1a_hex(&normalize_ws(&node.to_token_stream().to_string())),
            proof: ProofInfo::default(),
        });
    }
}

fn collect_loop_invariants(block: &syn::Block) -> Vec<String> {
    struct LoopInvCollector(Vec<String>);
    impl<'ast> Visit<'ast> for LoopInvCollector {
        fn visit_attribute(&mut self, attr: &'ast Attribute) {
            if attr_name(attr).as_deref() == Some("loop_invariant")
                && let Ok(list) = attr.meta.require_list()
            {
                let expr = extract_clause_expr(&list.tokens);
                self.0.push(normalize_ws(&expr.to_string()));
            }
        }
    }
    let mut c = LoopInvCollector(Vec::new());
    c.visit_block(block);
    c.0
}

struct PurityChecker<'a> {
    config: &'a RattleConfig,
    issues: Vec<String>,
}

impl<'a> PurityChecker<'a> {
    fn new(config: &'a RattleConfig) -> Self {
        Self {
            config,
            issues: Vec::new(),
        }
    }
}

impl<'ast> Visit<'ast> for PurityChecker<'_> {
    fn visit_expr_unsafe(&mut self, _: &'ast syn::ExprUnsafe) {
        self.issues.push("contains `unsafe` block".to_owned());
    }
    fn visit_expr_assign(&mut self, _: &'ast syn::ExprAssign) {
        self.issues
            .push("contains assignment expression".to_owned());
    }
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {
        self.issues.push("contains `async` block".to_owned());
    }
    fn visit_expr_await(&mut self, _: &'ast syn::ExprAwait) {
        self.issues.push("contains `.await`".to_owned());
    }
    fn visit_expr_reference(&mut self, node: &'ast syn::ExprReference) {
        if node.mutability.is_some() {
            self.issues.push("creates `&mut` reference".to_owned());
        }
        visit::visit_expr_reference(self, node);
    }
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let name = node.method.to_string();
        if self
            .config
            .policy
            .purity_denied_methods
            .iter()
            .any(|m| m == &name)
        {
            self.issues
                .push(format!("calls denied mutating method `.{name}()`"));
        }
        visit::visit_expr_method_call(self, node);
    }
    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(last) = node.path.segments.last() {
            let name = last.ident.to_string();
            if self
                .config
                .policy
                .purity_denied_macros
                .iter()
                .any(|m| m == &name)
            {
                self.issues.push(format!("invokes denied macro `{name}!`"));
            }
        }
    }
}

fn attr_name(attr: &Attribute) -> Option<String> {
    meta_path_name(attr.path())
}

fn meta_path_name(path: &syn::Path) -> Option<String> {
    let segs = &path.segments;
    match segs.len() {
        1 => Some(segs[0].ident.to_string()),
        2 if matches!(
            segs[0].ident.to_string().as_str(),
            "rattle_contracts" | "rattle_macros"
        ) =>
        {
            Some(segs[1].ident.to_string())
        }
        3 if segs[0].ident == "rattle_contracts" && segs[1].ident == "prelude" => {
            Some(segs[2].ident.to_string())
        }
        _ => None,
    }
}

fn matches_external_contract_attr(config: &RattleConfig, attr_path: &str) -> bool {
    let norm_attr = attr_path.trim_start_matches("::");
    config.policy.external_contract_attrs.iter().any(|pat| {
        let norm_pat: String = pat.chars().filter(|c| !c.is_whitespace()).collect();
        let norm_pat = norm_pat.trim_start_matches("::");
        !norm_pat.is_empty()
            && (norm_attr == norm_pat || norm_attr.ends_with(&format!("::{norm_pat}")))
    })
}

fn collect_meta(
    meta: &syn::Meta,
    line: usize,
    out: &mut ParsedAttrs,
    config: Option<&RattleConfig>,
    cfg_depth: usize,
) {
    match meta_path_name(meta.path()).as_deref() {
        Some("requires") => {
            if let Ok(list) = meta.require_list() {
                let expr = extract_clause_expr(&list.tokens);
                out.requires.push(normalize_ws(&expr.to_string()));
                out.raw_clauses.push(("requires".to_owned(), expr, line));
            }
        }
        Some("ensures") => {
            if let Ok(list) = meta.require_list() {
                let expr = extract_clause_expr(&list.tokens);
                out.ensures.push(normalize_ws(&expr.to_string()));
                out.raw_clauses.push(("ensures".to_owned(), expr, line));
            }
        }
        Some("ok_ensures") => {
            if let Ok(list) = meta.require_list() {
                let expr = extract_clause_expr(&list.tokens);
                out.ensures.push(format!(
                    "ret.is_ok() => ({})",
                    normalize_ws(&expr.to_string())
                ));
                out.raw_clauses.push(("ensures".to_owned(), expr, line));
            }
        }
        Some("err_ensures") => {
            if let Ok(list) = meta.require_list() {
                let expr = extract_clause_expr(&list.tokens);
                out.ensures.push(format!(
                    "ret.is_err() => ({})",
                    normalize_ws(&expr.to_string())
                ));
                out.raw_clauses.push(("ensures".to_owned(), expr, line));
            }
        }
        Some("some_ensures") => {
            if let Ok(list) = meta.require_list() {
                let expr = extract_clause_expr(&list.tokens);
                out.ensures.push(format!(
                    "ret.is_some() => ({})",
                    normalize_ws(&expr.to_string())
                ));
                out.raw_clauses.push(("ensures".to_owned(), expr, line));
            }
        }
        Some("none_ensures") => {
            if let Ok(list) = meta.require_list() {
                let expr = extract_clause_expr(&list.tokens);
                out.ensures.push(format!(
                    "ret.is_none() => ({})",
                    normalize_ws(&expr.to_string())
                ));
                out.raw_clauses.push(("ensures".to_owned(), expr, line));
            }
        }
        Some("invariant") => {
            if let Ok(list) = meta.require_list() {
                let expr = extract_clause_expr(&list.tokens);
                out.invariants.push(normalize_ws(&expr.to_string()));
                out.raw_clauses.push(("invariant".to_owned(), expr, line));
            }
        }
        Some("contract") => {
            if let Ok(list) = meta.require_list() {
                parse_contract_list(&list.tokens, line, out);
            }
        }
        Some("exempt") => {
            if let Ok(list) = meta.require_list() {
                out.exempt = parse_exempt_info(&list.tokens);
            }
        }
        Some("opaque") => out.is_opaque = true,
        Some("spec") => out.is_spec = true,
        Some("spec_fn") => out.is_spec_fn = true,
        Some("cfg_attr") => {
            if cfg_depth < 8
                && let Ok(list) = meta.require_list()
            {
                parse_cfg_attr_inner(&list.tokens, line, out, config, cfg_depth + 1);
            }
        }
        _ => {
            if let Some(cfg) = config {
                let attr_path = path_to_str(meta.path());
                if matches_external_contract_attr(cfg, &attr_path)
                    && let Some(expr) = extract_external_clause_tokens(meta)
                {
                    let last_seg = attr_path
                        .rsplit("::")
                        .next()
                        .unwrap_or(&attr_path)
                        .to_ascii_lowercase();
                    match last_seg.as_str() {
                        "requires" | "pre" | "debug_requires" | "test_requires" => {
                            out.requires.push(normalize_ws(&expr.to_string()));
                            out.raw_clauses.push(("requires".to_owned(), expr, line));
                        }
                        "ensures" | "post" | "debug_ensures" | "test_ensures" => {
                            let expr = strip_ensures_closure_prefix(expr);
                            out.ensures.push(normalize_ws(&expr.to_string()));
                            out.raw_clauses.push(("ensures".to_owned(), expr, line));
                        }
                        "ok_ensures" => {
                            let expr = strip_ensures_closure_prefix(expr);
                            out.ensures.push(format!(
                                "ret.is_ok() => ({})",
                                normalize_ws(&expr.to_string())
                            ));
                            out.raw_clauses.push(("ensures".to_owned(), expr, line));
                        }
                        "err_ensures" => {
                            let expr = strip_ensures_closure_prefix(expr);
                            out.ensures.push(format!(
                                "ret.is_err() => ({})",
                                normalize_ws(&expr.to_string())
                            ));
                            out.raw_clauses.push(("ensures".to_owned(), expr, line));
                        }
                        "some_ensures" => {
                            let expr = strip_ensures_closure_prefix(expr);
                            out.ensures.push(format!(
                                "ret.is_some() => ({})",
                                normalize_ws(&expr.to_string())
                            ));
                            out.raw_clauses.push(("ensures".to_owned(), expr, line));
                        }
                        "none_ensures" => {
                            let expr = strip_ensures_closure_prefix(expr);
                            out.ensures.push(format!(
                                "ret.is_none() => ({})",
                                normalize_ws(&expr.to_string())
                            ));
                            out.raw_clauses.push(("ensures".to_owned(), expr, line));
                        }
                        "invariant" | "debug_invariant" | "test_invariant" => {
                            out.invariants.push(normalize_ws(&expr.to_string()));
                            out.raw_clauses.push(("invariant".to_owned(), expr, line));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

fn extract_clause_expr(tokens: &TokenStream) -> TokenStream {
    let mut out = Vec::new();
    for tt in tokens.clone() {
        if let proc_macro2::TokenTree::Punct(ref p) = tt
            && p.as_char() == ','
        {
            break;
        }
        out.push(tt);
    }
    out.into_iter().collect()
}

fn parse_contract_list(tokens: &TokenStream, line: usize, out: &mut ParsedAttrs) {
    let tts: Vec<proc_macro2::TokenTree> = tokens.clone().into_iter().collect();
    let mut i = 0;
    while i < tts.len() {
        if let proc_macro2::TokenTree::Ident(id) = &tts[i]
            && let Some(proc_macro2::TokenTree::Group(g)) = tts.get(i + 1)
            && g.delimiter() == proc_macro2::Delimiter::Parenthesis
        {
            let expr = extract_clause_expr(&g.stream());
            match id.to_string().as_str() {
                "requires" => {
                    out.requires.push(normalize_ws(&expr.to_string()));
                    out.raw_clauses.push(("requires".to_owned(), expr, line));
                }
                "ensures" => {
                    out.ensures.push(normalize_ws(&expr.to_string()));
                    out.raw_clauses.push(("ensures".to_owned(), expr, line));
                }
                "ok_ensures" => {
                    let s = format!("ret.is_ok() => ({})", normalize_ws(&expr.to_string()));
                    out.ensures.push(s);
                    out.raw_clauses.push(("ensures".to_owned(), expr, line));
                }
                "err_ensures" => {
                    let s = format!("ret.is_err() => ({})", normalize_ws(&expr.to_string()));
                    out.ensures.push(s);
                    out.raw_clauses.push(("ensures".to_owned(), expr, line));
                }
                "some_ensures" => {
                    let s = format!("ret.is_some() => ({})", normalize_ws(&expr.to_string()));
                    out.ensures.push(s);
                    out.raw_clauses.push(("ensures".to_owned(), expr, line));
                }
                "none_ensures" => {
                    let s = format!("ret.is_none() => ({})", normalize_ws(&expr.to_string()));
                    out.ensures.push(s);
                    out.raw_clauses.push(("ensures".to_owned(), expr, line));
                }
                "invariant" => {
                    out.invariants.push(normalize_ws(&expr.to_string()));
                    out.raw_clauses.push(("invariant".to_owned(), expr, line));
                }
                "spec" => {
                    out.spec_refs.push(normalize_ws(&g.stream().to_string()));
                }
                _ => {}
            }
            i += 2;
            continue;
        }
        i += 1;
    }
}

fn parse_cfg_attr_inner(
    tokens: &TokenStream,
    line: usize,
    out: &mut ParsedAttrs,
    config: Option<&RattleConfig>,
    cfg_depth: usize,
) {
    let mut after_comma = false;
    let mut inner_tts = Vec::new();
    for tt in tokens.clone() {
        if !after_comma {
            if let proc_macro2::TokenTree::Punct(ref p) = tt
                && p.as_char() == ','
            {
                after_comma = true;
            }
        } else {
            inner_tts.push(tt);
        }
    }
    let inner: TokenStream = inner_tts.into_iter().collect();
    if inner.is_empty() {
        return;
    }
    let parser = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
    if let Ok(metas) = syn::parse::Parser::parse2(parser, inner) {
        for meta in metas {
            collect_meta(&meta, line, out, config, cfg_depth);
        }
    }
}

fn parse_exempt_info(tokens: &TokenStream) -> Option<ExemptionInfo> {
    let parser =
        syn::punctuated::Punctuated::<syn::MetaNameValue, syn::Token![,]>::parse_terminated;
    let pairs = syn::parse::Parser::parse2(parser, tokens.clone()).ok()?;
    let mut reason = None;
    let mut owner = None;
    let mut expires = None;
    for pair in pairs {
        let key = pair.path.get_ident()?.to_string();
        if let syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(s),
            ..
        }) = pair.value
        {
            match key.as_str() {
                "reason" => reason = Some(s.value()),
                "owner" => owner = Some(s.value()),
                "expires" => expires = Some(s.value()),
                _ => {}
            }
        }
    }
    reason.map(|reason| ExemptionInfo {
        reason,
        owner,
        expires,
    })
}

fn is_tautology(expr: &str) -> bool {
    let compact: String = expr.chars().filter(|c| !c.is_whitespace()).collect();
    let stripped = compact.trim_matches(|c| c == '(' || c == ')');
    if stripped == "true" {
        return true;
    }
    if let Some((lhs, rhs)) = stripped.split_once("==")
        && !lhs.is_empty()
        && lhs == rhs
        && !lhs.contains('.')
    {
        return true;
    }
    false
}

fn map_vis(vis: &syn::Visibility) -> Visibility {
    match vis {
        syn::Visibility::Public(_) => Visibility::Pub,
        syn::Visibility::Restricted(r) => {
            if r.path.is_ident("crate") {
                Visibility::PubCrate
            } else {
                Visibility::PubRestricted
            }
        }
        syn::Visibility::Inherited => Visibility::Private,
    }
}

fn span_line(span: Span) -> usize {
    span.start().line
}

fn normalize_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for part in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

/// Validates a Gregorian calendar `YYYY-MM-DD` date string (year >= 1970, MSRV 1.85 safe).
pub fn is_valid_iso_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let (Ok(y), Ok(m), Ok(d)) = (
        s[0..4].parse::<u32>(),
        s[5..7].parse::<u32>(),
        s[8..10].parse::<u32>(),
    ) else {
        return false;
    };
    if y < 1970 || !(1..=12).contains(&m) || d == 0 {
        return false;
    }
    let is_leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let max_day = match m {
        2 if is_leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    d <= max_day
}

/// Converts UNIX epoch seconds to UTC `YYYY-MM-DD` (Howard Hinnant algorithm).
pub fn unix_secs_to_iso_date(secs: u64) -> String {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Pure zero-dep UTC `YYYY-MM-DD` date from `SystemTime::now()`.
pub fn current_iso_date() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    unix_secs_to_iso_date(secs)
}

fn extract_inputs(sig: &syn::Signature) -> Vec<ParamSpec> {
    let mut out = Vec::with_capacity(sig.inputs.len());
    for arg in &sig.inputs {
        match arg {
            FnArg::Receiver(r) => {
                out.push(ParamSpec {
                    name: "self".to_owned(),
                    ty: normalize_ws(&r.to_token_stream().to_string()),
                    is_self: true,
                    is_ref: r.reference.is_some(),
                    is_mut_ref: r.reference.is_some() && r.mutability.is_some(),
                });
            }
            FnArg::Typed(pt) => {
                let name = match &*pt.pat {
                    syn::Pat::Ident(pi) => pi.ident.to_string(),
                    other => normalize_ws(&other.to_token_stream().to_string()),
                };
                let (is_ref, is_mut_ref) = match &*pt.ty {
                    syn::Type::Reference(tr) => (true, tr.mutability.is_some()),
                    _ => (false, false),
                };
                out.push(ParamSpec {
                    name,
                    ty: normalize_ws(&pt.ty.to_token_stream().to_string()),
                    is_self: false,
                    is_ref,
                    is_mut_ref,
                });
            }
        }
    }
    out
}

fn extract_output_ty(output: &syn::ReturnType) -> String {
    match output {
        syn::ReturnType::Default => "()".to_owned(),
        syn::ReturnType::Type(_, ty) => {
            if matches!(&**ty, syn::Type::Tuple(t) if t.elems.is_empty()) {
                "()".to_owned()
            } else {
                normalize_ws(&ty.to_token_stream().to_string())
            }
        }
    }
}

fn collect_calls_and_exits(block: &syn::Block) -> (Vec<String>, usize) {
    struct BodyMapper {
        calls: BTreeSet<String>,
        exits: usize,
    }
    impl<'ast> Visit<'ast> for BodyMapper {
        fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
            if let syn::Expr::Path(p) = &*node.func {
                let callee = normalize_ws(&p.path.to_token_stream().to_string());
                self.calls.insert(callee);
            }
            visit::visit_expr_call(self, node);
        }
        fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
            self.calls.insert(node.method.to_string());
            visit::visit_expr_method_call(self, node);
        }
        fn visit_expr_return(&mut self, node: &'ast syn::ExprReturn) {
            self.exits += 1;
            visit::visit_expr_return(self, node);
        }
        fn visit_expr_try(&mut self, node: &'ast syn::ExprTry) {
            self.exits += 1;
            visit::visit_expr_try(self, node);
        }
    }
    let mut mapper = BodyMapper {
        calls: BTreeSet::new(),
        exits: 1, // implicit tail return path
    };
    mapper.visit_block(block);
    (mapper.calls.into_iter().collect(), mapper.exits)
}

fn compute_unconstrained_inputs(
    inputs: &[ParamSpec],
    raw_clauses: &[(String, TokenStream, usize)],
) -> Vec<String> {
    let mut referenced = BTreeSet::new();
    for (_, ts, _) in raw_clauses {
        collect_idents_from_stream(ts.clone(), 0, &mut referenced);
    }
    inputs
        .iter()
        .filter(|p| !p.is_self && !p.name.starts_with('_'))
        .filter(|p| {
            p.name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .filter(|p| !referenced.contains(&p.name))
        .map(|p| p.name.clone())
        .collect()
}

fn collect_idents_from_stream(ts: TokenStream, depth: usize, out: &mut BTreeSet<String>) {
    if depth > 64 {
        return;
    }
    for tt in ts {
        match tt {
            proc_macro2::TokenTree::Ident(id) => {
                out.insert(id.to_string());
            }
            proc_macro2::TokenTree::Group(g) => {
                collect_idents_from_stream(g.stream(), depth + 1, out);
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct ModContext {
    in_spec: bool,
    is_opaque: bool,
}

fn strip_windows_verbatim(s: &str) -> Cow<'_, str> {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        Cow::Owned(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        Cow::Borrowed(rest)
    } else {
        Cow::Borrowed(s)
    }
}

fn strip_root_prefix(path: &Path, root: &Path, canon_root: Option<&Path>) -> String {
    if let Ok(rel) = path.strip_prefix(root) {
        return normalize_rel_path(rel);
    }
    if let Some(cr) = canon_root
        && let Ok(rel) = path.strip_prefix(cr)
    {
        return normalize_rel_path(rel);
    }
    let p_str = path.to_string_lossy();
    let p_clean = strip_windows_verbatim(&p_str);
    let r_str = root.to_string_lossy();
    let r_clean = strip_windows_verbatim(&r_str);
    if let Ok(rel) = Path::new(p_clean.as_ref()).strip_prefix(Path::new(r_clean.as_ref())) {
        return normalize_rel_path(rel);
    }
    if let Some(cr) = canon_root {
        let cr_str = cr.to_string_lossy();
        let cr_clean = strip_windows_verbatim(&cr_str);
        if let Ok(rel) = Path::new(p_clean.as_ref()).strip_prefix(Path::new(cr_clean.as_ref())) {
            return normalize_rel_path(rel);
        }
        if let Ok(cp) = std::fs::canonicalize(path)
            && let Ok(rel) = cp.strip_prefix(cr)
        {
            return normalize_rel_path(rel);
        }
    }
    let p_slash = p_clean.replace('\\', "/");
    let r_slash = r_clean.replace('\\', "/");
    let r_trimmed = r_slash.trim_end_matches('/');
    if let Some(rest) = p_slash.strip_prefix(r_trimmed)
        && let Some(rel) = rest.strip_prefix('/')
    {
        return normalize_rel_path(Path::new(rel));
    }
    normalize_rel_path(path)
}

fn mod_stem_from_rel(rel: &str) -> String {
    let stem = rel.trim_end_matches(".rs").replace(['/', '\\'], "::");
    stem.strip_suffix("::mod").unwrap_or(&stem).to_owned()
}

fn normalize_rel_path(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(s) => {
                let s = s.to_string_lossy();
                for seg in s.split(['/', '\\']) {
                    match seg {
                        "" | "." => {}
                        ".." => {
                            parts.pop();
                        }
                        other => parts.push(other.to_owned()),
                    }
                }
            }
        }
    }
    parts.join("/")
}

fn file_module_base_dir(rel: &str) -> PathBuf {
    let p = Path::new(rel);
    let parent = p.parent().unwrap_or(Path::new(""));
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if matches!(stem, "lib" | "main" | "mod") {
        parent.to_path_buf()
    } else {
        parent.join(stem)
    }
}

fn extract_path_attr(attrs: &[Attribute]) -> Option<String> {
    for attr in attrs {
        if attr.path().is_ident("path")
            && let syn::Meta::NameValue(nv) = &attr.meta
            && let Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) = &nv.value
        {
            return Some(s.value());
        }
    }
    None
}

fn has_cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        if let Ok(list) = attr.meta.require_list() {
            let mut it = list.tokens.clone().into_iter();
            if let Some(proc_macro2::TokenTree::Ident(id)) = it.next()
                && id == "test"
                && it.next().is_none()
            {
                return true;
            }
        }
        false
    })
}

fn extract_mod_markers(attrs: &[Attribute]) -> (bool, bool) {
    let mut is_opaque = false;
    let mut is_spec = false;
    for attr in attrs {
        match attr_name(attr).as_deref() {
            Some("opaque") => is_opaque = true,
            Some("spec") => is_spec = true,
            Some("cfg_attr") => {
                if let Ok(list) = attr.meta.require_list() {
                    let mut dummy = ParsedAttrs {
                        requires: Vec::new(),
                        ensures: Vec::new(),
                        invariants: Vec::new(),
                        spec_refs: Vec::new(),
                        exempt: None,
                        is_opaque: false,
                        is_spec: false,
                        is_spec_fn: false,
                        raw_clauses: Vec::new(),
                    };
                    parse_cfg_attr_inner(&list.tokens, 0, &mut dummy, None, 0);
                    is_opaque |= dummy.is_opaque;
                    is_spec |= dummy.is_spec;
                }
            }
            _ => {}
        }
    }
    (is_opaque, is_spec)
}

fn collect_mod_edges_from_items(
    items: &[syn::Item],
    cur_dir: &Path,
    cur_ctx: ModContext,
    out: &mut Vec<(String, ModContext)>,
) {
    for item in items {
        let syn::Item::Mod(m) = item else {
            continue;
        };
        if has_cfg_test(&m.attrs) {
            continue;
        }
        let (mod_opaque, mod_spec) = extract_mod_markers(&m.attrs);
        let next_ctx = ModContext {
            in_spec: cur_ctx.in_spec || mod_spec,
            is_opaque: cur_ctx.is_opaque || mod_opaque,
        };
        let path_attr = extract_path_attr(&m.attrs);
        if let Some((_, inner_items)) = &m.content {
            let next_dir = match path_attr {
                Some(p) => cur_dir.join(p),
                None => cur_dir.join(m.ident.to_string()),
            };
            collect_mod_edges_from_items(inner_items, &next_dir, next_ctx, out);
        } else if next_ctx.is_opaque || next_ctx.in_spec {
            match path_attr {
                Some(p) => {
                    out.push((normalize_rel_path(&cur_dir.join(p)), next_ctx));
                }
                None => {
                    let name = m.ident.to_string();
                    out.push((
                        normalize_rel_path(&cur_dir.join(format!("{name}.rs"))),
                        next_ctx,
                    ));
                    out.push((
                        normalize_rel_path(&cur_dir.join(&name).join("mod.rs")),
                        next_ctx,
                    ));
                }
            }
        }
    }
}

fn propagate_out_of_line_mod_contexts(
    parsed_files: &[(String, syn::File)],
) -> BTreeMap<String, ModContext> {
    let mut contexts: BTreeMap<String, ModContext> = parsed_files
        .iter()
        .map(|(rel, _)| (rel.clone(), ModContext::default()))
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for (rel, file) in parsed_files {
            let cur_ctx = contexts.get(rel).copied().unwrap_or_default();
            let base_dir = file_module_base_dir(rel);
            let mut edges = Vec::new();
            collect_mod_edges_from_items(&file.items, &base_dir, cur_ctx, &mut edges);
            for (target_rel, prop_ctx) in edges {
                if let Some(existing) = contexts.get_mut(&target_rel) {
                    let updated = ModContext {
                        in_spec: existing.in_spec || prop_ctx.in_spec,
                        is_opaque: existing.is_opaque || prop_ctx.is_opaque,
                    };
                    if updated != *existing {
                        *existing = updated;
                        changed = true;
                    }
                }
            }
        }
    }
    contexts
}

fn path_to_str(path: &syn::Path) -> String {
    path.segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect::<Vec<_>>()
        .join("::")
}

fn extract_external_clause_tokens(meta: &syn::Meta) -> Option<TokenStream> {
    match meta {
        syn::Meta::List(list) => {
            let expr = extract_clause_expr(&list.tokens);
            if expr.is_empty() { None } else { Some(expr) }
        }
        syn::Meta::NameValue(nv) => Some(nv.value.to_token_stream()),
        syn::Meta::Path(_) => None,
    }
}

fn strip_ensures_closure_prefix(tokens: TokenStream) -> TokenStream {
    if let Ok(Expr::Closure(c)) = syn::parse2::<Expr>(tokens.clone())
        && c.inputs.len() == 1
    {
        let param_ident = match &c.inputs[0] {
            syn::Pat::Ident(pi) => Some(&pi.ident),
            syn::Pat::Type(pt) => match &*pt.pat {
                syn::Pat::Ident(pi) => Some(&pi.ident),
                _ => None,
            },
            _ => None,
        };
        if let Some(id) = param_ident
            && (id == "ret" || id == "result")
        {
            return c.body.to_token_stream();
        }
    }
    tokens
}

fn extract_type_param_names(generics: &syn::Generics) -> Vec<String> {
    generics
        .type_params()
        .map(|tp| tp.ident.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_date_conversion_and_validation_handle_leap_years() {
        assert_eq!(unix_secs_to_iso_date(0), "1970-01-01");
        assert_eq!(unix_secs_to_iso_date(951_782_400), "2000-02-29");
        assert_eq!(unix_secs_to_iso_date(1_709_164_800), "2024-02-29");
        assert_eq!(unix_secs_to_iso_date(4_107_542_400), "2100-03-01");
        assert!(is_valid_iso_date("2024-02-29"));
        assert!(!is_valid_iso_date("2026-02-29"));
        assert!(!is_valid_iso_date("2026-02-31"));
        assert!(!is_valid_iso_date("9999-99-99"));
        assert!(!is_valid_iso_date("2026/01/01"));
    }

    #[test]
    fn external_contract_attrs_and_generics_and_out_of_line_mods_work() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/nested")).expect("mkdir");
        std::fs::write(
            root.join("src/lib.rs"),
            r#"
#[opaque]
mod a_secret;

#[spec]
mod b_specs;

#[opaque]
#[path = "nested/custom_opaque.rs"]
mod custom_mod;

#[::contracts::requires(x > 0)]
#[my_crate::contracts::ensures(ret >= x)]
pub fn ext_fn<T, U: Clone>(x: u32, _v: T, _u: U) -> u32 {
    x
}

pub struct Map<K>(K);
impl<K> Map<K> {
    #[requires(true)]
    pub fn get<V>(&self, _k: &K, _v: V) {}
}
"#,
        )
        .expect("write lib.rs");

        // Alphabetically before `src/lib.rs` to verify order-independent propagation.
        std::fs::write(
            root.join("src/a_secret.rs"),
            r#"
pub struct Vault {
    pub raw_key: u64,
}
"#,
        )
        .expect("write a_secret.rs");

        std::fs::write(
            root.join("src/b_specs.rs"),
            r#"
pub fn uncontracted_spec_helper() {}
"#,
        )
        .expect("write b_specs.rs");

        std::fs::write(
            root.join("src/nested/custom_opaque.rs"),
            r#"
#[requires(n > 0)]
pub fn hidden_entry(n: u32) -> u32 { n }
"#,
        )
        .expect("write custom_opaque.rs");

        let mut cfg = RattleConfig::default();
        cfg.policy.external_contract_attrs = vec![
            "contracts::requires".to_owned(),
            "contracts::ensures".to_owned(),
        ];

        let scan = scan_workspace(root, &cfg, None, None).expect("scan");

        let ext_item = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::ext_fn"))
            .expect("ext_fn item");
        assert_eq!(ext_item.status, rattle_ir::ContractStatus::Contracted);
        assert_eq!(ext_item.requires, vec!["x > 0"]);
        assert_eq!(ext_item.ensures, vec!["ret >= x"]);
        assert_eq!(ext_item.generics, vec!["T", "U"]);

        let get_item = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::get"))
            .expect("Map::get item");
        assert_eq!(get_item.generics, vec!["K", "V"]);

        assert!(
            scan.diagnostics
                .iter()
                .any(|d| d.rule == "opaque_field_leak" && d.file == "src/a_secret.rs"),
            "expected opaque_field_leak propagated to src/a_secret.rs: {:?}",
            scan.diagnostics
        );

        let hidden = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::hidden_entry"))
            .expect("hidden_entry");
        assert!(hidden.opaque, "expected #[path] opaque propagation");

        let spec_helper = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::uncontracted_spec_helper"))
            .expect("spec helper");
        assert_eq!(spec_helper.status, rattle_ir::ContractStatus::NotApplicable);
        assert!(
            !scan
                .diagnostics
                .iter()
                .any(|d| d.item_id == spec_helper.id && d.rule == "missing_contract"),
            "#[spec] out-of-line module should not require contracts"
        );
    }

    #[test]
    fn mod_stem_and_cfg_test_skipping_work() {
        assert_eq!(mod_stem_from_rel("src/foo/mod.rs"), "src::foo");
        assert_eq!(mod_stem_from_rel("src/mod.rs"), "src");
        assert_eq!(mod_stem_from_rel("src/lib.rs"), "src::lib");

        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/foo")).expect("mkdir");
        std::fs::write(
            root.join("src/foo/mod.rs"),
            r#"
#[requires(x > 0)]
pub fn widget(x: u32) -> u32 { x }

#[cfg(test)]
mod tests {
    pub fn uncontracted_test_helper() {}
}

#[cfg(not(test))]
pub mod prod_sub {
    pub fn missing_prod_fn() {}
}
"#,
        )
        .expect("write mod.rs");

        let cfg = RattleConfig::default();
        let scan = scan_workspace(root, &cfg, None, None).expect("scan");

        let widget = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id == "src::foo::widget")
            .expect("expected src::foo::widget without ::mod");
        assert_eq!(widget.status, rattle_ir::ContractStatus::Contracted);

        assert!(
            !scan
                .manifest
                .items
                .iter()
                .any(|i| i.id.contains("uncontracted_test_helper")),
            "#[cfg(test)] mod should be skipped"
        );
        assert!(
            !scan
                .diagnostics
                .iter()
                .any(|d| d.item_id.contains("uncontracted_test_helper")),
            "#[cfg(test)] mod should not emit diagnostics"
        );
        assert!(
            scan.diagnostics
                .iter()
                .any(|d| d.item_id == "src::foo::prod_sub::missing_prod_fn"
                    && d.rule == "missing_contract"),
            "#[cfg(not(test))] mod must still be audited: {:?}",
            scan.diagnostics
        );
    }

    #[test]
    fn external_attrs_msg_stripping_closures_io_gaps_and_cfg_attr_variants() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(
            root.join("src/lib.rs"),
            r#"
#[contracts::contract_trait]
pub trait IgnoredTraitMarker {
    #[contracts::requires(x > 0, "x must be positive")]
    #[contracts::ensures(ret >= x, "monotonic")]
    fn step(&self, x: u32) -> u32;
}

#[contracts::requires(x > 0, "must be positive")]
#[core::contracts::ensures(|ret| ret > x)]
pub fn ext_with_msg_and_closure(x: u32) -> u32 {
    x + 1
}

#[contracts::invariant(self.count > 0, "non-zero count")]
pub struct Counter {
    count: u32,
}

#[cfg_attr(kani, kani::requires(a > 0))]
#[cfg_attr(feature = "x", rattle_contracts::ensures(ret >= a))]
pub fn cfg_qualified(a: u32) -> u32 {
    a
}

#[cfg_attr(feature = "x", opaque)]
pub mod secret_cfg {
    pub struct Inner {
        pub raw_token: u64,
    }
}

#[cfg_attr(feature = "x", spec_fn)]
pub fn helper_spec_fn(x: u32) -> u32 {
    x
}

#[cfg_attr(feature = "x", spec)]
pub mod helper_spec_mod {
    pub fn helper_uncontracted() {}
}
"#,
        )
        .expect("write lib.rs");

        let mut cfg = RattleConfig::default();
        cfg.policy.external_contract_attrs = vec![
            "contracts::requires".to_owned(),
            "contracts::ensures".to_owned(),
            "contracts::invariant".to_owned(),
            "contracts::contract_trait".to_owned(),
            "kani::requires".to_owned(),
            "core::contracts::ensures".to_owned(),
        ];

        let scan = scan_workspace(root, &cfg, None, None).expect("scan");

        let trait_step = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::step"))
            .expect("step");
        assert_eq!(trait_step.requires, vec!["x > 0"]);
        assert_eq!(trait_step.ensures, vec!["ret >= x"]);

        let ext = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::ext_with_msg_and_closure"))
            .expect("ext_with_msg_and_closure");
        assert_eq!(ext.requires, vec!["x > 0"]);
        assert_eq!(ext.ensures, vec!["ret > x"]);
        assert!(
            ext.unconstrained_inputs.is_empty(),
            "external clauses must populate raw_clauses so --warn-io-gaps does not falsely fire: {:?}",
            ext.unconstrained_inputs
        );
        assert!(ext.constrains_output);

        let counter = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::Counter"))
            .expect("Counter");
        assert_eq!(counter.invariants, vec!["self . count > 0"]);
        assert_eq!(counter.status, rattle_ir::ContractStatus::Contracted);

        let cfg_fn = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::cfg_qualified"))
            .expect("cfg_qualified");
        assert_eq!(cfg_fn.requires, vec!["a > 0"]);
        assert_eq!(cfg_fn.ensures, vec!["ret >= a"]);
        assert!(cfg_fn.unconstrained_inputs.is_empty());

        assert!(
            scan.diagnostics
                .iter()
                .any(|d| d.rule == "opaque_field_leak" && d.item_id.ends_with("::Inner")),
            "bare #[cfg_attr(feature = \"x\", opaque)] should activate opaque auditing: {:?}",
            scan.diagnostics
        );

        let spec_fn_item = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::helper_spec_fn"))
            .expect("helper_spec_fn");
        assert_eq!(
            spec_fn_item.status,
            rattle_ir::ContractStatus::NotApplicable
        );

        let spec_mod_item = scan
            .manifest
            .items
            .iter()
            .find(|i| i.id.ends_with("::helper_uncontracted"))
            .expect("helper_uncontracted");
        assert_eq!(
            spec_mod_item.status,
            rattle_ir::ContractStatus::NotApplicable
        );

        // Ensure `contracts::contract_trait` was NOT misclassified into any item's ensures.
        assert!(
            !scan
                .manifest
                .items
                .iter()
                .any(|i| i.ensures.iter().any(|e| e.contains("contract_trait")))
        );
    }

    #[test]
    fn normalize_rel_path_and_verbatim_prefix_handling() {
        assert_eq!(
            normalize_rel_path(Path::new(r"src\foo\.\bar\..\baz.rs")),
            "src/foo/baz.rs"
        );
        assert_eq!(
            normalize_rel_path(Path::new("./src/a/../lib.rs")),
            "src/lib.rs"
        );
        assert_eq!(
            strip_root_prefix(
                Path::new(r"\\?\C:\workspace\repo\src\lib.rs"),
                Path::new(r"C:\workspace\repo"),
                None,
            ),
            "src/lib.rs"
        );
        assert_eq!(
            strip_root_prefix(
                Path::new(r"\\?\UNC\server\share\repo\src\lib.rs"),
                Path::new(r"\\server\share\repo"),
                None,
            ),
            "src/lib.rs"
        );
    }
}

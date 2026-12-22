use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, Group, Spacing, TokenStream, TokenTree};
use quote::quote;
use rattle_ir::{ContractItem, ContractManifest, ContractStatus, ItemKind, Visibility};
use syn::visit::Visit;
use syn::visit_mut::{self, VisitMut};

use crate::config::{MAX_SOURCE_BYTES, read_to_string_bounded};

const MAX_DEPTH: usize = 64;
const MAX_TYPE_DEPTH: usize = 16;

#[derive(Debug, Clone, Default)]
pub struct CodegenOptions {
    pub arbitrary: bool,
    pub type_bindings: BTreeMap<String, String>,
    pub unwind: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedHarness {
    pub item_id: String,
    pub harness_name: Option<String>,
    pub skip_reason: Option<String>,
    pub invariant_checked: bool,
    pub ctor_item_id: Option<String>,
}

pub struct GeneratedSuite {
    pub code: String,
    pub generated: usize,
    pub skipped: usize,
    pub harnesses: Vec<GeneratedHarness>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PassMode {
    Owned,
    Ref,
    MutRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CtorReturn {
    Direct,
    Option,
    Result,
}

struct ConstructorCandidate<'a> {
    item: &'a ContractItem,
    ret_kind: CtorReturn,
    priority: u8,
}

/// Attempts to infer the package crate identifier from `<root>/Cargo.toml`.
///
/// Prefers `[lib].name` over `[package].name` (normalizing `-` to `_`), and
/// inspects single-member `[workspace]` roots before falling back to `"crate"`.
#[must_use]
pub fn detect_crate_name(root: &Path) -> String {
    detect_crate_name_depth(root, 0)
}

fn detect_crate_name_depth(root: &Path, depth: usize) -> String {
    let manifest_path = root.join("Cargo.toml");
    let Ok(raw) = read_to_string_bounded(&manifest_path, MAX_SOURCE_BYTES) else {
        return "crate".to_owned();
    };
    let Ok(val) = toml::from_str::<toml::Value>(&raw) else {
        return "crate".to_owned();
    };
    if let Some(lib_name) = val
        .get("lib")
        .and_then(|l| l.get("name"))
        .and_then(toml::Value::as_str)
    {
        return lib_name.replace('-', "_");
    }
    if let Some(pkg_name) = val
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
    {
        return pkg_name.replace('-', "_");
    }
    if depth == 0
        && let Some(members) = val
            .get("workspace")
            .and_then(|w| w.get("members"))
            .and_then(toml::Value::as_array)
        && members.len() == 1
        && let Some(member) = members[0].as_str()
        && !member.contains(['*', '?', '['])
    {
        return detect_crate_name_depth(&root.join(member), depth + 1);
    }
    "crate".to_owned()
}

fn ensure_resolved_crate_name(crate_name: &str) -> Result<String, String> {
    let trimmed = crate_name.trim();
    if trimmed.is_empty() || trimmed == "crate" {
        return Err(
            "cannot infer target crate name (workspace-root or missing Cargo.toml); pass --root <package-dir> or --crate-name <name>"
                .to_owned(),
        );
    }
    Ok(sanitize_ident(trimmed))
}

fn manifest_allows_rattle_invariant(manifest: &ContractManifest, crate_ident: &str) -> bool {
    let manifest_path = Path::new(&manifest.workspace_root).join("Cargo.toml");
    let Ok(raw) = read_to_string_bounded(&manifest_path, MAX_SOURCE_BYTES) else {
        return true;
    };
    let Ok(val) = toml::from_str::<toml::Value>(&raw) else {
        return true;
    };
    // Preserve synthetic unit tests that pass `workspace_root = "."` while running inside `cargo-rattle-contracts`.
    if manifest.workspace_root == "." {
        let pkg_name = detect_crate_name(Path::new(&manifest.workspace_root));
        if pkg_name != "crate" && pkg_name != crate_ident {
            return true;
        }
    }
    let deps = val.get("dependencies").and_then(toml::Value::as_table);
    let dev_deps = val.get("dev-dependencies").and_then(toml::Value::as_table);
    let targets = val.get("target").and_then(toml::Value::as_table);
    if deps.is_none() && dev_deps.is_none() && targets.is_none() {
        return true;
    }
    deps.is_some_and(deps_has_rattle_contracts)
        || dev_deps.is_some_and(deps_has_rattle_contracts)
        || target_deps_has_rattle_contracts(&val)
}

fn deps_has_rattle_contracts(deps: &toml::map::Map<String, toml::Value>) -> bool {
    deps.iter().any(|(k, v)| {
        k == "rattle-contracts"
            || k == "rattle_contracts"
            || v.get("package")
                .and_then(toml::Value::as_str)
                .is_some_and(|p| p == "rattle-contracts" || p == "rattle_contracts")
    })
}

fn target_deps_has_rattle_contracts(val: &toml::Value) -> bool {
    let Some(targets) = val.get("target").and_then(toml::Value::as_table) else {
        return false;
    };
    targets.values().any(|t| {
        t.get("dependencies")
            .and_then(toml::Value::as_table)
            .is_some_and(deps_has_rattle_contracts)
            || t.get("dev-dependencies")
                .and_then(toml::Value::as_table)
                .is_some_and(deps_has_rattle_contracts)
    })
}

fn fn_qualifier_skip_reason(signature: &str) -> Option<&'static str> {
    let wrapped = format!("{signature} {{}}");
    if let Ok(item_fn) = syn::parse_str::<syn::ItemFn>(&wrapped) {
        if item_fn.sig.asyncness.is_some() {
            return Some("async fn requires an executor runtime");
        }
        if item_fn.sig.unsafety.is_some() {
            return Some("unsafe fn requires explicit safety preconditions");
        }
        return None;
    }
    let Ok(ts) = signature.parse::<TokenStream>() else {
        return None;
    };
    let mut is_async = false;
    let mut is_unsafe = false;
    for tt in ts {
        if let TokenTree::Ident(id) = tt {
            if id == "fn" {
                break;
            }
            if id == "async" {
                is_async = true;
            } else if id == "unsafe" {
                is_unsafe = true;
            }
        }
    }
    if is_async {
        return Some("async fn requires an executor runtime");
    }
    if is_unsafe {
        return Some("unsafe fn requires explicit safety preconditions");
    }
    None
}

/// Generates a `proptest` integration test suite from a `ContractManifest`.
#[allow(dead_code)]
pub fn generate_proptest_suite(
    manifest: &ContractManifest,
    crate_name: &str,
    include_private: bool,
) -> Result<GeneratedSuite, String> {
    generate_proptest_suite_with_options(
        manifest,
        crate_name,
        include_private,
        &CodegenOptions::default(),
    )
}

/// Generates a `proptest` integration test suite with configurable fallback and generic bindings.
pub fn generate_proptest_suite_with_options(
    manifest: &ContractManifest,
    crate_name: &str,
    include_private: bool,
    opts: &CodegenOptions,
) -> Result<GeneratedSuite, String> {
    let crate_ident = ensure_resolved_crate_name(crate_name)?;
    let allow_rattle_invariant = manifest_allows_rattle_invariant(manifest, &crate_ident);
    let invariant_types = collect_invariant_types(manifest);
    let constructors = index_constructors(manifest, include_private);
    let mut body = String::new();
    let mut skipped_notes = Vec::new();
    let mut used_names = BTreeSet::new();
    let mut generated = 0usize;
    let mut skipped = 0usize;
    let mut uses_arbitrary = false;

    for item in &manifest.items {
        if !matches!(item.kind, ItemKind::Fn | ItemKind::Method)
            || item.status != ContractStatus::Contracted
        {
            continue;
        }
        if !include_private && item.visibility != Visibility::Pub {
            continue;
        }
        if item.requires.is_empty() && item.ensures.is_empty() {
            skipped += 1;
            skipped_notes.push(format!(
                "// SKIPPED `{}`: no requires/ensures clauses",
                item.id
            ));
            continue;
        }
        if let Some(reason) = fn_qualifier_skip_reason(&item.signature) {
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            continue;
        }
        if let Some(missing) = missing_generic_bindings(&item.generics, &opts.type_bindings) {
            skipped += 1;
            skipped_notes.push(format!(
                "// SKIPPED `{}`: generic parameter(s) [{}] require --type-binding T=<Type>",
                item.id,
                missing.join(", ")
            ));
            continue;
        }

        let self_param = item.inputs.iter().find(|p| p.is_self);
        if let Some(sp) = self_param {
            let Some((owner_id, method_name)) = item.id.rsplit_once("::") else {
                skipped += 1;
                skipped_notes.push(format!(
                    "// SKIPPED `{}`: no compatible constructor (new/with_capacity/default) discovered",
                    item.id
                ));
                continue;
            };

            let mut ctor_plan = None;
            if let Some(candidates) = constructors.get(&normalize_owner_key(owner_id)) {
                for cand in candidates {
                    if let Some(plan) = build_proptest_ctor_plan(
                        cand,
                        &crate_ident,
                        &opts.type_bindings,
                        opts,
                        &mut uses_arbitrary,
                    ) {
                        ctor_plan = Some(plan);
                        break;
                    }
                }
            }

            let Some(ctor_plan) = ctor_plan else {
                skipped += 1;
                skipped_notes.push(format!(
                    "// SKIPPED `{}`: no compatible constructor (new/with_capacity/default) discovered",
                    item.id
                ));
                continue;
            };

            let mut strategies = ctor_plan.strategies;
            let mut mut_bindings = ctor_plan.mut_bindings;
            let mut call_args = Vec::new();
            let mut unsupported_ty: Option<String> = None;

            for p in item.inputs.iter().filter(|p| !p.is_self) {
                let bound_ty = substitute_type_params(&p.ty, &opts.type_bindings);
                match map_proptest_strategy(&bound_ty, 0, &crate_ident, opts, &mut uses_arbitrary) {
                    Some((strat, mode)) => {
                        let arg_name = sanitize_ident(&p.name);
                        strategies.push(format!("{arg_name} in {strat}"));
                        match mode {
                            PassMode::Owned => call_args.push(arg_name),
                            PassMode::Ref => call_args.push(format!("&{arg_name}")),
                            PassMode::MutRef => {
                                mut_bindings.push(arg_name.clone());
                                call_args.push(format!("&mut {arg_name}"));
                            }
                        }
                    }
                    None => {
                        unsupported_ty = Some(format!("{}: {}", p.name, p.ty));
                        break;
                    }
                }
            }
            if let Some(reason) = unsupported_ty {
                skipped += 1;
                skipped_notes.push(format!(
                    "// SKIPPED `{}`: unsupported parameter type ({reason})",
                    item.id
                ));
                continue;
            }

            let mut old_bindings = Vec::new();
            let mut seen_old = Vec::new();
            let mut lowered_reqs = Vec::new();
            let mut lowered_enss = Vec::new();
            let mut lower_err = None;

            for req in &item.requires {
                match lower_contract_expr(req, false, false, true, &mut old_bindings, &mut seen_old)
                {
                    Ok(s) => lowered_reqs.push(s),
                    Err(e) => {
                        lower_err = Some(e);
                        break;
                    }
                }
            }
            if lower_err.is_none() {
                for ens in &item.ensures {
                    match lower_contract_expr(
                        ens,
                        true,
                        false,
                        true,
                        &mut old_bindings,
                        &mut seen_old,
                    ) {
                        Ok(s) => lowered_enss.push(s),
                        Err(e) => {
                            lower_err = Some(e);
                            break;
                        }
                    }
                }
            }
            if let Some(reason) = lower_err {
                skipped += 1;
                skipped_notes.push(format!(
                    "// SKIPPED `{}`: failed lowering expression ({reason})",
                    item.id
                ));
                continue;
            }

            let method_turbofish = build_method_turbofish(item, &opts.type_bindings);
            let test_name = unique_name(
                &format!("prop_{}", sanitize_ident(&item.id)).to_ascii_lowercase(),
                &mut used_names,
            );
            let has_inv = invariant_types.contains(&strip_owner_generics(owner_id));

            generated += 1;
            let _ = writeln!(body, "    #[test]");
            let _ = writeln!(body, "    fn {test_name}({}) {{", strategies.join(", "));
            for arg in &mut_bindings {
                let _ = writeln!(body, "        let mut {arg} = {arg};");
            }
            for req in &ctor_plan.requires {
                let _ = writeln!(body, "        proptest::prop_assume!({req});");
            }
            let ctor_call = format!(
                "{}({})",
                ctor_plan.call_path,
                ctor_plan.call_args.join(", ")
            );
            match ctor_plan.ret_kind {
                CtorReturn::Direct => {
                    let _ = writeln!(body, "        let mut __self = {ctor_call};");
                }
                CtorReturn::Option => {
                    let _ = writeln!(body, "        let mut __self = match {ctor_call} {{");
                    let _ = writeln!(body, "            Some(v) => v,");
                    let _ = writeln!(body, "            None => return Ok(()),");
                    let _ = writeln!(body, "        }};");
                }
                CtorReturn::Result => {
                    let _ = writeln!(body, "        let mut __self = match {ctor_call} {{");
                    let _ = writeln!(body, "            Ok(v) => v,");
                    let _ = writeln!(body, "            Err(_) => return Ok(()),");
                    let _ = writeln!(body, "        }};");
                }
            }
            for req in &lowered_reqs {
                let _ = writeln!(body, "        proptest::prop_assume!({req});");
            }
            for (ident, expr) in &old_bindings {
                let _ = writeln!(body, "        let {ident} = ({expr}).clone();");
            }
            let _ = writeln!(
                body,
                "        let ret = __self.{method_name}{method_turbofish}({});",
                call_args.join(", ")
            );
            for ens in &lowered_enss {
                let _ = writeln!(body, "        proptest::prop_assert!({ens});");
            }
            if has_inv && sp.is_ref {
                if allow_rattle_invariant {
                    let _ = writeln!(
                        body,
                        "        proptest::prop_assert!(::rattle_contracts::Invariant::check_invariant(&__self));"
                    );
                } else {
                    let _ = writeln!(
                        body,
                        "        // NOTE: skipped ::rattle_contracts::Invariant::check_invariant(&__self); `rattle-contracts` not in [dependencies]"
                    );
                }
            }
            let _ = writeln!(body, "    }}\n");
            continue;
        }

        let mut strategies = Vec::new();
        let mut mut_bindings = Vec::new();
        let mut call_args = Vec::new();
        let mut unsupported_ty: Option<String> = None;
        for p in &item.inputs {
            let bound_ty = substitute_type_params(&p.ty, &opts.type_bindings);
            match map_proptest_strategy(&bound_ty, 0, &crate_ident, opts, &mut uses_arbitrary) {
                Some((strat, mode)) => {
                    let arg_name = sanitize_ident(&p.name);
                    strategies.push(format!("{arg_name} in {strat}"));
                    match mode {
                        PassMode::Owned => call_args.push(arg_name),
                        PassMode::Ref => call_args.push(format!("&{arg_name}")),
                        PassMode::MutRef => {
                            mut_bindings.push(arg_name.clone());
                            call_args.push(format!("&mut {arg_name}"));
                        }
                    }
                }
                None => {
                    unsupported_ty = Some(format!("{}: {}", p.name, p.ty));
                    break;
                }
            }
        }
        if let Some(reason) = unsupported_ty {
            skipped += 1;
            skipped_notes.push(format!(
                "// SKIPPED `{}`: unsupported parameter type ({reason})",
                item.id
            ));
            continue;
        }

        let call_path = build_call_path(&crate_ident, item, &opts.type_bindings);
        let test_name = unique_name(
            &format!("prop_{}", sanitize_ident(&item.id)).to_ascii_lowercase(),
            &mut used_names,
        );

        let mut old_bindings = Vec::new();
        let mut seen_old = Vec::new();
        let mut lowered_reqs = Vec::new();
        let mut lowered_enss = Vec::new();
        let mut lower_err = None;

        for req in &item.requires {
            match lower_contract_expr(req, false, false, false, &mut old_bindings, &mut seen_old) {
                Ok(s) => lowered_reqs.push(s),
                Err(e) => {
                    lower_err = Some(e);
                    break;
                }
            }
        }
        if lower_err.is_none() {
            for ens in &item.ensures {
                match lower_contract_expr(ens, true, false, false, &mut old_bindings, &mut seen_old)
                {
                    Ok(s) => lowered_enss.push(s),
                    Err(e) => {
                        lower_err = Some(e);
                        break;
                    }
                }
            }
        }
        if let Some(reason) = lower_err {
            skipped += 1;
            skipped_notes.push(format!(
                "// SKIPPED `{}`: failed lowering expression ({reason})",
                item.id
            ));
            continue;
        }

        generated += 1;
        let _ = writeln!(body, "    #[test]");
        let _ = writeln!(body, "    fn {test_name}({}) {{", strategies.join(", "));
        for arg in &mut_bindings {
            let _ = writeln!(body, "        let mut {arg} = {arg};");
        }
        for req in &lowered_reqs {
            let _ = writeln!(body, "        proptest::prop_assume!({req});");
        }
        for (ident, expr) in &old_bindings {
            let _ = writeln!(body, "        let {ident} = ({expr}).clone();");
        }
        let _ = writeln!(
            body,
            "        let ret = {call_path}({});",
            call_args.join(", ")
        );
        for ens in &lowered_enss {
            let _ = writeln!(body, "        proptest::prop_assert!({ens});");
        }
        let _ = writeln!(body, "    }}\n");
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "// Generated by `cargo rattle-contracts proptest` (v{}).",
        env!("CARGO_PKG_VERSION")
    );
    let _ = writeln!(
        out,
        "// Add `proptest = \"1\"` under `[dev-dependencies]` to run this suite."
    );
    if uses_arbitrary {
        let _ = writeln!(
            out,
            "// `--arbitrary` active: add `arbitrary = {{ version = \"1\", features = [\"derive\"] }}` under `[dev-dependencies]`."
        );
    }
    let _ = writeln!(out, "// Generated: {generated}, Skipped: {skipped}");
    for note in &skipped_notes {
        let _ = writeln!(out, "{note}");
    }
    let _ = writeln!(out);
    if generated > 0 {
        let _ = writeln!(
            out,
            "#![allow(clippy::double_parens, clippy::nonminimal_bool, clippy::clone_on_copy)]"
        );
        let _ = writeln!(out);
        let _ = writeln!(out, "use proptest::prelude::*;");
        let _ = writeln!(out);
        if uses_arbitrary {
            let _ = writeln!(
                out,
                "fn any_arbitrary<T: for<'a> arbitrary::Arbitrary<'a> + core::fmt::Debug>() -> impl proptest::strategy::Strategy<Value = T> {{"
            );
            let _ = writeln!(
                out,
                "    proptest::collection::vec(proptest::arbitrary::any::<u8>(), 0..256).prop_filter_map(\"arbitrary::Arbitrary failed\", |bytes| {{"
            );
            let _ = writeln!(
                out,
                "        let mut u = arbitrary::Unstructured::new(&bytes);"
            );
            let _ = writeln!(out, "        T::arbitrary(&mut u).ok()");
            let _ = writeln!(out, "    }})");
            let _ = writeln!(out, "}}");
            let _ = writeln!(out);
        }
        let _ = writeln!(out, "proptest! {{");
        out.push_str(&body);
        let _ = writeln!(out, "}}");
    }

    syn::parse_file(&out)
        .map_err(|e| format!("internal codegen error (invalid proptest Rust syntax): {e}"))?;

    Ok(GeneratedSuite {
        code: out,
        generated,
        skipped,
        harnesses: Vec::new(),
    })
}

/// Generates `#[cfg(kani)]` proof harnesses (plus `#[kani::requires]` / `#[kani::ensures]` lowering comments).
#[allow(dead_code)]
pub fn generate_kani_harnesses(
    manifest: &ContractManifest,
    crate_name: &str,
    include_private: bool,
) -> Result<GeneratedSuite, String> {
    generate_kani_harnesses_with_options(
        manifest,
        crate_name,
        include_private,
        &CodegenOptions::default(),
    )
}

/// Generates `#[cfg(kani)]` proof harnesses with configurable arbitrary fallback and generic bindings.
pub fn generate_kani_harnesses_with_options(
    manifest: &ContractManifest,
    crate_name: &str,
    include_private: bool,
    opts: &CodegenOptions,
) -> Result<GeneratedSuite, String> {
    let crate_ident = ensure_resolved_crate_name(crate_name)?;
    let allow_rattle_invariant = manifest_allows_rattle_invariant(manifest, &crate_ident);
    let invariant_types = collect_invariant_types(manifest);
    let constructors = index_constructors(manifest, include_private);
    let mut body = String::new();
    let mut skipped_notes = Vec::new();
    let mut used_names = BTreeSet::new();
    let mut generated = 0usize;
    let mut skipped = 0usize;
    let mut harnesses = Vec::new();

    for item in &manifest.items {
        if !matches!(item.kind, ItemKind::Fn | ItemKind::Method)
            || item.status != ContractStatus::Contracted
        {
            continue;
        }
        if !include_private && item.visibility != Visibility::Pub {
            continue;
        }
        if item.requires.is_empty() && item.ensures.is_empty() {
            let reason = "no requires/ensures clauses".to_owned();
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: None,
                skip_reason: Some(reason),
                invariant_checked: false,
                ctor_item_id: None,
            });
            continue;
        }
        if let Some(reason) = fn_qualifier_skip_reason(&item.signature) {
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: None,
                skip_reason: Some(reason.to_owned()),
                invariant_checked: false,
                ctor_item_id: None,
            });
            continue;
        }
        if let Some(missing) = missing_generic_bindings(&item.generics, &opts.type_bindings) {
            let reason = format!(
                "generic parameter(s) [{}] require --type-binding T=<Type>",
                missing.join(", ")
            );
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: None,
                skip_reason: Some(reason),
                invariant_checked: false,
                ctor_item_id: None,
            });
            continue;
        }

        let self_param = item.inputs.iter().find(|p| p.is_self);
        if let Some(sp) = self_param {
            let Some((owner_id, method_name)) = item.id.rsplit_once("::") else {
                let reason =
                    "no compatible constructor (new/with_capacity/default) discovered".to_owned();
                skipped += 1;
                skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
                harnesses.push(GeneratedHarness {
                    item_id: item.id.clone(),
                    harness_name: None,
                    skip_reason: Some(reason),
                    invariant_checked: false,
                    ctor_item_id: None,
                });
                continue;
            };

            let mut ctor_plan = None;
            if let Some(candidates) = constructors.get(&normalize_owner_key(owner_id)) {
                for cand in candidates {
                    if let Some(plan) =
                        build_kani_ctor_plan(cand, &crate_ident, &opts.type_bindings, opts)
                    {
                        ctor_plan = Some(plan);
                        break;
                    }
                }
            }

            let Some(ctor_plan) = ctor_plan else {
                let reason =
                    "no compatible constructor (new/with_capacity/default) discovered".to_owned();
                skipped += 1;
                skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
                harnesses.push(GeneratedHarness {
                    item_id: item.id.clone(),
                    harness_name: None,
                    skip_reason: Some(reason),
                    invariant_checked: false,
                    ctor_item_id: None,
                });
                continue;
            };

            let mut decls = Vec::new();
            let mut call_args = Vec::new();
            let mut unsupported_ty: Option<String> = None;
            for p in item.inputs.iter().filter(|p| !p.is_self) {
                let bound_ty = substitute_type_params(&p.ty, &opts.type_bindings);
                match map_kani_param(&p.name, &bound_ty, 0, &crate_ident, opts) {
                    Some((param_decls, call_arg)) => {
                        decls.extend(param_decls);
                        call_args.push(call_arg);
                    }
                    None => {
                        unsupported_ty = Some(format!("{}: {}", p.name, p.ty));
                        break;
                    }
                }
            }
            if let Some(ty_desc) = unsupported_ty {
                let reason = format!("unsupported Kani symbolic type ({ty_desc})");
                skipped += 1;
                skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
                harnesses.push(GeneratedHarness {
                    item_id: item.id.clone(),
                    harness_name: None,
                    skip_reason: Some(reason),
                    invariant_checked: false,
                    ctor_item_id: Some(ctor_plan.item_id),
                });
                continue;
            }

            let mut old_bindings = Vec::new();
            let mut seen_old = Vec::new();
            let mut kani_reqs = Vec::new();
            let mut kani_enss = Vec::new();
            let mut contract_attr_enss = Vec::new();
            let mut lower_err = None;

            for req in &item.requires {
                match lower_contract_expr(req, false, false, true, &mut old_bindings, &mut seen_old)
                {
                    Ok(s) => kani_reqs.push(s),
                    Err(e) => {
                        lower_err = Some(e);
                        break;
                    }
                }
            }
            if lower_err.is_none() {
                for ens in &item.ensures {
                    match lower_contract_expr(
                        ens,
                        true,
                        false,
                        true,
                        &mut old_bindings,
                        &mut seen_old,
                    ) {
                        Ok(s) => kani_enss.push(s),
                        Err(e) => {
                            lower_err = Some(e);
                            break;
                        }
                    }
                    let mut attr_old = Vec::new();
                    let mut attr_seen = Vec::new();
                    if let Ok(s) =
                        lower_contract_expr(ens, true, true, true, &mut attr_old, &mut attr_seen)
                    {
                        contract_attr_enss.push(s);
                    }
                }
            }
            if let Some(err_desc) = lower_err {
                let reason = format!("failed lowering expression ({err_desc})");
                skipped += 1;
                skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
                harnesses.push(GeneratedHarness {
                    item_id: item.id.clone(),
                    harness_name: None,
                    skip_reason: Some(reason),
                    invariant_checked: false,
                    ctor_item_id: Some(ctor_plan.item_id),
                });
                continue;
            }

            let method_turbofish = build_method_turbofish(item, &opts.type_bindings);
            let harness_name = unique_name(
                &format!("verify_{}", sanitize_ident(&item.id)).to_ascii_lowercase(),
                &mut used_names,
            );
            let has_inv = invariant_types.contains(&strip_owner_generics(owner_id));
            let invariant_checked = has_inv && sp.is_ref && allow_rattle_invariant;

            generated += 1;
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: Some(harness_name.clone()),
                skip_reason: None,
                invariant_checked,
                ctor_item_id: Some(ctor_plan.item_id),
            });
            let _ = writeln!(body, "    // Kani contract equivalent for `{}`:", item.id);
            for req in &kani_reqs {
                let _ = writeln!(body, "    // #[kani::requires({req})]");
            }
            for ens in &contract_attr_enss {
                let _ = writeln!(body, "    // #[kani::ensures(|result| {ens})]");
            }
            let _ = writeln!(body, "    #[kani::proof]");
            if let Some(unwind) = opts.unwind {
                let _ = writeln!(body, "    #[kani::unwind({unwind})]");
            }
            let _ = writeln!(body, "    fn {harness_name}() {{");
            for decl in &ctor_plan.decls {
                let _ = writeln!(body, "        {decl}");
            }
            for req in &ctor_plan.requires {
                let _ = writeln!(body, "        kani::assume({req});");
            }
            let ctor_call = format!(
                "{}({})",
                ctor_plan.call_path,
                ctor_plan.call_args.join(", ")
            );
            match ctor_plan.ret_kind {
                CtorReturn::Direct => {
                    let _ = writeln!(body, "        let mut __self = {ctor_call};");
                }
                CtorReturn::Option => {
                    let _ = writeln!(body, "        let mut __self = match {ctor_call} {{");
                    let _ = writeln!(body, "            Some(v) => v,");
                    let _ = writeln!(body, "            None => return,");
                    let _ = writeln!(body, "        }};");
                }
                CtorReturn::Result => {
                    let _ = writeln!(body, "        let mut __self = match {ctor_call} {{");
                    let _ = writeln!(body, "            Ok(v) => v,");
                    let _ = writeln!(body, "            Err(_) => return,");
                    let _ = writeln!(body, "        }};");
                }
            }
            for decl in &decls {
                let _ = writeln!(body, "        {decl}");
            }
            for req in &kani_reqs {
                let _ = writeln!(body, "        kani::assume({req});");
            }
            for (ident, expr) in &old_bindings {
                let _ = writeln!(body, "        let {ident} = ({expr}).clone();");
            }
            let _ = writeln!(
                body,
                "        let ret = __self.{method_name}{method_turbofish}({});",
                call_args.join(", ")
            );
            let _ = writeln!(
                body,
                "        kani::cover!(true, \"rattle_post_reachable\");"
            );
            for ens in &kani_enss {
                let _ = writeln!(
                    body,
                    "        kani::assert({ens}, \"rattle ensures failed\");"
                );
            }
            if has_inv && sp.is_ref {
                if allow_rattle_invariant {
                    let _ = writeln!(
                        body,
                        "        kani::assert(::rattle_contracts::Invariant::check_invariant(&__self), \"rattle invariant failed\");"
                    );
                } else {
                    let _ = writeln!(
                        body,
                        "        // NOTE: skipped ::rattle_contracts::Invariant::check_invariant(&__self); `rattle-contracts` not in [dependencies]"
                    );
                }
            }
            let _ = writeln!(body, "    }}\n");
            continue;
        }

        let mut decls = Vec::new();
        let mut call_args = Vec::new();
        let mut unsupported_ty: Option<String> = None;
        for p in &item.inputs {
            let bound_ty = substitute_type_params(&p.ty, &opts.type_bindings);
            match map_kani_param(&p.name, &bound_ty, 0, &crate_ident, opts) {
                Some((param_decls, call_arg)) => {
                    decls.extend(param_decls);
                    call_args.push(call_arg);
                }
                None => {
                    unsupported_ty = Some(format!("{}: {}", p.name, p.ty));
                    break;
                }
            }
        }
        if let Some(ty_desc) = unsupported_ty {
            let reason = format!("unsupported Kani symbolic type ({ty_desc})");
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: None,
                skip_reason: Some(reason),
                invariant_checked: false,
                ctor_item_id: None,
            });
            continue;
        }

        let call_path = build_call_path(&crate_ident, item, &opts.type_bindings);
        let harness_name = unique_name(
            &format!("verify_{}", sanitize_ident(&item.id)).to_ascii_lowercase(),
            &mut used_names,
        );

        let mut old_bindings = Vec::new();
        let mut seen_old = Vec::new();
        let mut kani_reqs = Vec::new();
        let mut kani_enss = Vec::new();
        let mut contract_attr_enss = Vec::new();
        let mut lower_err = None;

        for req in &item.requires {
            match lower_contract_expr(req, false, false, false, &mut old_bindings, &mut seen_old) {
                Ok(s) => kani_reqs.push(s),
                Err(e) => {
                    lower_err = Some(e);
                    break;
                }
            }
        }
        if lower_err.is_none() {
            for ens in &item.ensures {
                match lower_contract_expr(ens, true, false, false, &mut old_bindings, &mut seen_old)
                {
                    Ok(s) => kani_enss.push(s),
                    Err(e) => {
                        lower_err = Some(e);
                        break;
                    }
                }
                let mut attr_old = Vec::new();
                let mut attr_seen = Vec::new();
                if let Ok(s) =
                    lower_contract_expr(ens, true, true, false, &mut attr_old, &mut attr_seen)
                {
                    contract_attr_enss.push(s);
                }
            }
        }
        if let Some(err_desc) = lower_err {
            let reason = format!("failed lowering expression ({err_desc})");
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: None,
                skip_reason: Some(reason),
                invariant_checked: false,
                ctor_item_id: None,
            });
            continue;
        }

        generated += 1;
        harnesses.push(GeneratedHarness {
            item_id: item.id.clone(),
            harness_name: Some(harness_name.clone()),
            skip_reason: None,
            invariant_checked: false,
            ctor_item_id: None,
        });
        let _ = writeln!(body, "    // Kani contract equivalent for `{}`:", item.id);
        for req in &kani_reqs {
            let _ = writeln!(body, "    // #[kani::requires({req})]");
        }
        for ens in &contract_attr_enss {
            let _ = writeln!(body, "    // #[kani::ensures(|result| {ens})]");
        }
        let _ = writeln!(body, "    #[kani::proof]");
        if let Some(unwind) = opts.unwind {
            let _ = writeln!(body, "    #[kani::unwind({unwind})]");
        }
        let _ = writeln!(body, "    fn {harness_name}() {{");
        for decl in &decls {
            let _ = writeln!(body, "        {decl}");
        }
        for req in &kani_reqs {
            let _ = writeln!(body, "        kani::assume({req});");
        }
        for (ident, expr) in &old_bindings {
            let _ = writeln!(body, "        let {ident} = ({expr}).clone();");
        }
        let _ = writeln!(
            body,
            "        let ret = {call_path}({});",
            call_args.join(", ")
        );
        let _ = writeln!(
            body,
            "        kani::cover!(true, \"rattle_post_reachable\");"
        );
        for ens in &kani_enss {
            let _ = writeln!(
                body,
                "        kani::assert({ens}, \"rattle ensures failed\");"
            );
        }
        let _ = writeln!(body, "    }}\n");
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "// Generated by `cargo rattle-contracts kani` (v{}).",
        env!("CARGO_PKG_VERSION")
    );
    let _ = writeln!(
        out,
        "// Run with `cargo kani` (requires `kani-verifier` toolchain)."
    );
    let _ = writeln!(out, "// Generated: {generated}, Skipped: {skipped}");
    for note in &skipped_notes {
        let _ = writeln!(out, "{note}");
    }
    let _ = writeln!(out);
    if generated > 0 {
        let _ = writeln!(out, "#[cfg(kani)]");
        let _ = writeln!(out, "mod rattle_kani_proofs {{");
        out.push_str(&body);
        let _ = writeln!(out, "}}");
    }

    syn::parse_file(&out)
        .map_err(|e| format!("internal codegen error (invalid Kani Rust syntax): {e}"))?;

    Ok(GeneratedSuite {
        code: out,
        generated,
        skipped,
        harnesses,
    })
}

struct ProptestCtorPlan {
    call_path: String,
    ret_kind: CtorReturn,
    strategies: Vec<String>,
    mut_bindings: Vec<String>,
    call_args: Vec<String>,
    requires: Vec<String>,
}

struct KaniCtorPlan {
    item_id: String,
    call_path: String,
    ret_kind: CtorReturn,
    decls: Vec<String>,
    call_args: Vec<String>,
    requires: Vec<String>,
}

fn build_proptest_ctor_plan(
    cand: &ConstructorCandidate<'_>,
    crate_ident: &str,
    bindings: &BTreeMap<String, String>,
    opts: &CodegenOptions,
    uses_arbitrary: &mut bool,
) -> Option<ProptestCtorPlan> {
    if missing_generic_bindings(&cand.item.generics, bindings).is_some() {
        return None;
    }

    let mut strategies = Vec::new();
    let mut mut_bindings = Vec::new();
    let mut call_args = Vec::new();
    let mut rename_map = BTreeMap::new();

    for p in &cand.item.inputs {
        let bound_ty = substitute_type_params(&p.ty, bindings);
        let (strat, mode) = map_proptest_strategy(&bound_ty, 0, crate_ident, opts, uses_arbitrary)?;
        let raw_ident = sanitize_ident(&p.name);
        let ctor_ident = sanitize_ident(&format!("ctor_{raw_ident}"));
        rename_map.insert(raw_ident, ctor_ident.clone());
        strategies.push(format!("{ctor_ident} in {strat}"));
        match mode {
            PassMode::Owned => call_args.push(ctor_ident),
            PassMode::Ref => call_args.push(format!("&{ctor_ident}")),
            PassMode::MutRef => {
                mut_bindings.push(ctor_ident.clone());
                call_args.push(format!("&mut {ctor_ident}"));
            }
        }
    }

    let mut requires = Vec::new();
    let mut old_bindings = Vec::new();
    let mut seen_old = Vec::new();
    for req in &cand.item.requires {
        let lowered = lower_contract_expr_with_renames(
            req,
            false,
            false,
            false,
            &rename_map,
            &mut old_bindings,
            &mut seen_old,
        )
        .ok()?;
        requires.push(lowered);
    }

    Some(ProptestCtorPlan {
        call_path: build_call_path(crate_ident, cand.item, bindings),
        ret_kind: cand.ret_kind,
        strategies,
        mut_bindings,
        call_args,
        requires,
    })
}

fn build_kani_ctor_plan(
    cand: &ConstructorCandidate<'_>,
    crate_ident: &str,
    bindings: &BTreeMap<String, String>,
    opts: &CodegenOptions,
) -> Option<KaniCtorPlan> {
    if missing_generic_bindings(&cand.item.generics, bindings).is_some() {
        return None;
    }

    let mut decls = Vec::new();
    let mut call_args = Vec::new();
    let mut rename_map = BTreeMap::new();

    for p in &cand.item.inputs {
        let bound_ty = substitute_type_params(&p.ty, bindings);
        let raw_ident = sanitize_ident(&p.name);
        let ctor_ident = sanitize_ident(&format!("ctor_{raw_ident}"));
        rename_map.insert(raw_ident, ctor_ident.clone());
        let (param_decls, call_arg) = map_kani_param(&ctor_ident, &bound_ty, 0, crate_ident, opts)?;
        decls.extend(param_decls);
        call_args.push(call_arg);
    }

    let mut requires = Vec::new();
    let mut old_bindings = Vec::new();
    let mut seen_old = Vec::new();
    for req in &cand.item.requires {
        let lowered = lower_contract_expr_with_renames(
            req,
            false,
            false,
            false,
            &rename_map,
            &mut old_bindings,
            &mut seen_old,
        )
        .ok()?;
        requires.push(lowered);
    }

    Some(KaniCtorPlan {
        item_id: cand.item.id.clone(),
        call_path: build_call_path(crate_ident, cand.item, bindings),
        ret_kind: cand.ret_kind,
        decls,
        call_args,
        requires,
    })
}

pub(crate) fn collect_invariant_types(manifest: &ContractManifest) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for item in &manifest.items {
        if matches!(item.kind, ItemKind::Struct | ItemKind::Enum) && !item.invariants.is_empty() {
            out.insert(strip_owner_generics(&item.id));
        }
    }
    out
}

fn index_constructors<'a>(
    manifest: &'a ContractManifest,
    include_private: bool,
) -> BTreeMap<String, Vec<ConstructorCandidate<'a>>> {
    let mut map: BTreeMap<String, Vec<ConstructorCandidate<'a>>> = BTreeMap::new();
    for item in &manifest.items {
        if !matches!(item.kind, ItemKind::Method | ItemKind::Fn) {
            continue;
        }
        if !include_private && item.visibility != Visibility::Pub {
            continue;
        }
        if item.inputs.iter().any(|p| p.is_self) {
            continue;
        }
        if fn_qualifier_skip_reason(&item.signature).is_some() {
            continue;
        }
        let Some((owner_id, method_name)) = item.id.rsplit_once("::") else {
            continue;
        };
        let priority = match method_name {
            "new" => 0,
            "with_capacity" => 1,
            "default" => 2,
            _ => continue,
        };
        let owner_short = owner_id
            .rsplit("::")
            .next()
            .unwrap_or(owner_id)
            .split('<')
            .next()
            .unwrap_or("")
            .trim();
        let Some(ret_kind) = classify_ctor_return(&item.output_ty, owner_short) else {
            continue;
        };
        map.entry(normalize_owner_key(owner_id))
            .or_default()
            .push(ConstructorCandidate {
                item,
                ret_kind,
                priority,
            });
    }
    for list in map.values_mut() {
        list.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.item.id.cmp(&b.item.id)));
    }
    map
}

fn normalize_owner_key(owner_id: &str) -> String {
    owner_id.chars().filter(|c| !c.is_whitespace()).collect()
}

pub(crate) fn strip_owner_generics(owner_id: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for seg in owner_id.split("::") {
        let base = seg.split('<').next().unwrap_or(seg).trim();
        if !base.is_empty() {
            parts.push(base.to_owned());
        }
    }
    parts.join("::")
}

fn classify_ctor_return(output_ty: &str, owner_short: &str) -> Option<CtorReturn> {
    let parsed: syn::Type = syn::parse_str(output_ty).ok()?;
    classify_ctor_return_type(&parsed, owner_short)
}

fn classify_ctor_return_type(ty: &syn::Type, owner_short: &str) -> Option<CtorReturn> {
    match ty {
        syn::Type::Paren(p) => classify_ctor_return_type(&p.elem, owner_short),
        syn::Type::Path(tp) if tp.qself.is_none() => {
            let seg = tp.path.segments.last()?;
            let ident = seg.ident.to_string();
            if is_self_or_owner(&ident, owner_short) {
                return Some(CtorReturn::Direct);
            }
            if let syn::PathArguments::AngleBracketed(ab) = &seg.arguments {
                let type_args: Vec<&syn::Type> = ab
                    .args
                    .iter()
                    .filter_map(|arg| match arg {
                        syn::GenericArgument::Type(t) => Some(t),
                        _ => None,
                    })
                    .collect();
                if ident == "Option" && type_args.len() == 1 {
                    if is_self_or_owner_type(type_args[0], owner_short) {
                        return Some(CtorReturn::Option);
                    }
                } else if ident == "Result"
                    && type_args.len() == 2
                    && is_self_or_owner_type(type_args[0], owner_short)
                {
                    return Some(CtorReturn::Result);
                }
            }
            None
        }
        _ => None,
    }
}

fn is_self_or_owner(ident: &str, owner_short: &str) -> bool {
    ident == "Self" || (!owner_short.is_empty() && ident == owner_short)
}

fn is_self_or_owner_type(ty: &syn::Type, owner_short: &str) -> bool {
    match ty {
        syn::Type::Paren(p) => is_self_or_owner_type(&p.elem, owner_short),
        syn::Type::Path(tp) if tp.qself.is_none() => tp
            .path
            .segments
            .last()
            .is_some_and(|seg| is_self_or_owner(&seg.ident.to_string(), owner_short)),
        _ => false,
    }
}

fn missing_generic_bindings<'a>(
    generics: &'a [String],
    bindings: &BTreeMap<String, String>,
) -> Option<Vec<&'a str>> {
    if generics.is_empty() {
        return None;
    }
    let missing: Vec<&str> = generics
        .iter()
        .filter(|g| !bindings.contains_key(g.as_str()))
        .map(String::as_str)
        .collect();
    if missing.is_empty() {
        None
    } else {
        Some(missing)
    }
}

fn substitute_type_params(ty: &str, bindings: &BTreeMap<String, String>) -> String {
    if bindings.is_empty() {
        return ty.to_owned();
    }
    if let Ok(mut parsed) = syn::parse_str::<syn::Type>(ty) {
        let mut sub = TypeParamSubstituter { bindings };
        sub.visit_type_mut(&mut parsed);
        quote!(#parsed).to_string()
    } else {
        ty.to_owned()
    }
}

struct TypeParamSubstituter<'a> {
    bindings: &'a BTreeMap<String, String>,
}

impl VisitMut for TypeParamSubstituter<'_> {
    fn visit_type_mut(&mut self, node: &mut syn::Type) {
        if let syn::Type::Path(tp) = node
            && tp.qself.is_none()
            && tp.path.leading_colon.is_none()
            && tp.path.segments.len() == 1
            && tp.path.segments[0].arguments.is_empty()
        {
            let name = tp.path.segments[0].ident.to_string();
            if let Some(concrete) = self.bindings.get(&name)
                && let Ok(rep) = syn::parse_str::<syn::Type>(concrete)
            {
                *node = rep;
                return;
            }
        }
        visit_mut::visit_type_mut(self, node);
    }
}

fn build_call_path(
    crate_ident: &str,
    item: &ContractItem,
    bindings: &BTreeMap<String, String>,
) -> String {
    let mut parts: Vec<&str> = item.id.split("::").collect();
    // Strip leading `src::lib`, `src::main`, `src`, or `examples::<pkg>::src::lib|main`.
    if let Some(pos) = parts.iter().position(|p| *p == "src") {
        let mut drop_end = pos + 1;
        if matches!(parts.get(drop_end), Some(&"lib" | &"main")) {
            drop_end += 1;
        }
        parts = parts[drop_end..].to_vec();
    }
    parts.retain(|p| *p != "mod");
    let raw_path = if parts.is_empty() {
        crate_ident.to_owned()
    } else {
        format!("{crate_ident}::{}", parts.join("::"))
    };

    if item.generics.is_empty() {
        return normalize_turbofish_path(&raw_path, bindings);
    }

    let mut path_str = normalize_turbofish_path(&raw_path, bindings);
    let sig_generics = fn_generics_from_signature(&item.signature);
    let extra_generics: Vec<String> = if !sig_generics.is_empty() {
        sig_generics
            .into_iter()
            .filter_map(|g| bindings.get(&g).cloned())
            .collect()
    } else if item.kind == ItemKind::Fn {
        item.generics
            .iter()
            .filter_map(|g| bindings.get(g).cloned())
            .collect()
    } else if !raw_path.contains('<') {
        item.generics
            .iter()
            .filter_map(|g| bindings.get(g).cloned())
            .collect()
    } else {
        Vec::new()
    };

    if !extra_generics.is_empty() && !path_str.ends_with('>') {
        let _ = write!(path_str, "::<{}>", extra_generics.join(", "));
    }
    path_str
}

fn build_method_turbofish(item: &ContractItem, bindings: &BTreeMap<String, String>) -> String {
    let sig_generics = fn_generics_from_signature(&item.signature);
    let bound: Vec<String> = sig_generics
        .into_iter()
        .filter_map(|g| bindings.get(&g).cloned())
        .collect();
    if bound.is_empty() {
        String::new()
    } else {
        format!("::<{}>", bound.join(", "))
    }
}

fn fn_generics_from_signature(signature: &str) -> Vec<String> {
    let wrapped = format!("{signature} {{}}");
    let Ok(item_fn) = syn::parse_str::<syn::ItemFn>(&wrapped) else {
        return Vec::new();
    };
    item_fn
        .sig
        .generics
        .type_params()
        .map(|tp| tp.ident.to_string())
        .collect()
}

fn normalize_turbofish_path(raw_path: &str, bindings: &BTreeMap<String, String>) -> String {
    if !raw_path.contains('<') {
        return raw_path.to_owned();
    }
    let Ok(mut tp) = syn::parse_str::<syn::TypePath>(raw_path) else {
        return raw_path.to_owned();
    };
    let mut sub = TypeParamSubstituter { bindings };
    for seg in &mut tp.path.segments {
        sub.visit_path_arguments_mut(&mut seg.arguments);
    }
    let mut rendered_segs = Vec::with_capacity(tp.path.segments.len());
    for seg in &tp.path.segments {
        let ident = &seg.ident;
        match &seg.arguments {
            syn::PathArguments::None => rendered_segs.push(ident.to_string()),
            syn::PathArguments::AngleBracketed(ab) => {
                let args: Vec<String> = ab.args.iter().map(|a| quote!(#a).to_string()).collect();
                rendered_segs.push(format!("{ident}::<{}>", args.join(", ")));
            }
            syn::PathArguments::Parenthesized(p) => {
                rendered_segs.push(format!("{ident}{}", quote!(#p)));
            }
        }
    }
    rendered_segs.join("::")
}

fn sanitize_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    let trimmed = out.trim_matches('_');
    let mut s = if trimmed.is_empty() {
        "item".to_owned()
    } else {
        trimmed.to_owned()
    };
    if s.starts_with(|c: char| c.is_ascii_digit()) {
        s.insert(0, '_');
    }
    if matches!(
        s.as_str(),
        "as" | "break"
            | "const"
            | "continue"
            | "crate"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "async"
            | "await"
            | "dyn"
            | "abstract"
            | "become"
            | "box"
            | "do"
            | "final"
            | "macro"
            | "override"
            | "priv"
            | "typeof"
            | "unsized"
            | "virtual"
            | "yield"
            | "try"
    ) {
        s.push_str("_arg");
    }
    s
}

fn unique_name(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{base}_{idx}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        idx += 1;
    }
}

fn map_proptest_strategy(
    ty: &str,
    depth: usize,
    crate_ident: &str,
    opts: &CodegenOptions,
    uses_arbitrary: &mut bool,
) -> Option<(String, PassMode)> {
    if depth > MAX_TYPE_DEPTH {
        return None;
    }
    let parsed: syn::Type = syn::parse_str(ty).ok()?;
    map_proptest_syn_type(&parsed, depth, crate_ident, opts, uses_arbitrary)
}

fn map_proptest_syn_type(
    ty: &syn::Type,
    depth: usize,
    crate_ident: &str,
    opts: &CodegenOptions,
    uses_arbitrary: &mut bool,
) -> Option<(String, PassMode)> {
    if depth > MAX_TYPE_DEPTH {
        return None;
    }
    match ty {
        syn::Type::Paren(p) => {
            map_proptest_syn_type(&p.elem, depth + 1, crate_ident, opts, uses_arbitrary)
        }
        syn::Type::Tuple(t) => {
            if t.elems.is_empty() {
                return Some(("proptest::strategy::Just(())".to_owned(), PassMode::Owned));
            }
            let mut strats = Vec::with_capacity(t.elems.len());
            for elem in &t.elems {
                let (strat, mode) =
                    map_proptest_syn_type(elem, depth + 1, crate_ident, opts, uses_arbitrary)?;
                if mode != PassMode::Owned {
                    return None;
                }
                strats.push(strat);
            }
            let tuple_strat = if strats.len() == 1 {
                format!("({},)", strats[0])
            } else {
                format!("({})", strats.join(", "))
            };
            Some((tuple_strat, PassMode::Owned))
        }
        syn::Type::Array(a) => {
            let len = parse_array_len(&a.len)?;
            if len > 32 {
                return None;
            }
            let (elem_strat, mode) =
                map_proptest_syn_type(&a.elem, depth + 1, crate_ident, opts, uses_arbitrary)?;
            if mode != PassMode::Owned {
                return None;
            }
            if len == 0 {
                return Some(("proptest::strategy::Just([])".to_owned(), PassMode::Owned));
            }
            Some((
                format!("proptest::array::uniform{len}({elem_strat})"),
                PassMode::Owned,
            ))
        }
        syn::Type::Reference(r) => {
            let mode = if r.mutability.is_some() {
                PassMode::MutRef
            } else {
                PassMode::Ref
            };
            if is_str_type(&r.elem) {
                return Some(("\".{0,32}\"".to_owned(), mode));
            }
            if let syn::Type::Slice(s) = &*r.elem {
                let (elem_strat, elem_mode) =
                    map_proptest_syn_type(&s.elem, depth + 1, crate_ident, opts, uses_arbitrary)?;
                if elem_mode != PassMode::Owned {
                    return None;
                }
                return Some((
                    format!("proptest::collection::vec({elem_strat}, 0..16)"),
                    mode,
                ));
            }
            let (inner_strat, inner_mode) =
                map_proptest_syn_type(&r.elem, depth + 1, crate_ident, opts, uses_arbitrary)?;
            if inner_mode != PassMode::Owned {
                return None;
            }
            Some((inner_strat, mode))
        }
        syn::Type::Path(tp) if tp.qself.is_none() => {
            if let Some(seg) = tp.path.segments.last() {
                let ident_s = seg.ident.to_string();
                if matches!(seg.arguments, syn::PathArguments::None) {
                    if tp.path.segments.len() == 1 && is_scalar_type(&ident_s) {
                        return Some((
                            format!("proptest::arbitrary::any::<{ident_s}>()"),
                            PassMode::Owned,
                        ));
                    }
                    if ident_s == "String" {
                        return Some(("\".{0,32}\"".to_owned(), PassMode::Owned));
                    }
                }
                if let syn::PathArguments::AngleBracketed(ab) = &seg.arguments {
                    let args: Vec<&syn::Type> = ab
                        .args
                        .iter()
                        .filter_map(|arg| match arg {
                            syn::GenericArgument::Type(t) => Some(t),
                            _ => None,
                        })
                        .collect();
                    match (ident_s.as_str(), args.as_slice()) {
                        ("Vec", [inner]) => {
                            let (s, m) = map_proptest_syn_type(
                                inner,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            if m == PassMode::Owned {
                                return Some((
                                    format!("proptest::collection::vec({s}, 0..16)"),
                                    PassMode::Owned,
                                ));
                            }
                            return None;
                        }
                        ("Option", [inner]) => {
                            let (s, m) = map_proptest_syn_type(
                                inner,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            if m == PassMode::Owned {
                                return Some((
                                    format!("proptest::option::of({s})"),
                                    PassMode::Owned,
                                ));
                            }
                            return None;
                        }
                        ("Result", [ok_ty, err_ty]) => {
                            let (ok_s, ok_m) = map_proptest_syn_type(
                                ok_ty,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            let (err_s, err_m) = map_proptest_syn_type(
                                err_ty,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            if ok_m == PassMode::Owned && err_m == PassMode::Owned {
                                return Some((
                                    format!(
                                        "proptest::prop_oneof![({ok_s}).prop_map(Ok), ({err_s}).prop_map(Err)]"
                                    ),
                                    PassMode::Owned,
                                ));
                            }
                            return None;
                        }
                        ("BTreeSet", [inner]) => {
                            let (s, m) = map_proptest_syn_type(
                                inner,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            if m == PassMode::Owned {
                                return Some((
                                    format!("proptest::collection::btree_set({s}, 0..16)"),
                                    PassMode::Owned,
                                ));
                            }
                            return None;
                        }
                        ("HashSet", [inner]) => {
                            let (s, m) = map_proptest_syn_type(
                                inner,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            if m == PassMode::Owned {
                                return Some((
                                    format!("proptest::collection::hash_set({s}, 0..16)"),
                                    PassMode::Owned,
                                ));
                            }
                            return None;
                        }
                        ("BTreeMap", [k_ty, v_ty]) => {
                            let (ks, km) = map_proptest_syn_type(
                                k_ty,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            let (vs, vm) = map_proptest_syn_type(
                                v_ty,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            if km == PassMode::Owned && vm == PassMode::Owned {
                                return Some((
                                    format!("proptest::collection::btree_map({ks}, {vs}, 0..16)"),
                                    PassMode::Owned,
                                ));
                            }
                            return None;
                        }
                        ("HashMap", [k_ty, v_ty]) => {
                            let (ks, km) = map_proptest_syn_type(
                                k_ty,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            let (vs, vm) = map_proptest_syn_type(
                                v_ty,
                                depth + 1,
                                crate_ident,
                                opts,
                                uses_arbitrary,
                            )?;
                            if km == PassMode::Owned && vm == PassMode::Owned {
                                return Some((
                                    format!("proptest::collection::hash_map({ks}, {vs}, 0..16)"),
                                    PassMode::Owned,
                                ));
                            }
                            return None;
                        }
                        _ => {}
                    }
                }
            }
            if opts.arbitrary && !is_str_type(ty) {
                let resolved = resolve_crate_type(ty, crate_ident);
                *uses_arbitrary = true;
                return Some((format!("any_arbitrary::<{resolved}>()"), PassMode::Owned));
            }
            None
        }
        _ => {
            if opts.arbitrary {
                let resolved = resolve_crate_type(ty, crate_ident);
                *uses_arbitrary = true;
                Some((format!("any_arbitrary::<{resolved}>()"), PassMode::Owned))
            } else {
                None
            }
        }
    }
}

fn map_kani_param(
    name: &str,
    ty: &str,
    depth: usize,
    crate_ident: &str,
    opts: &CodegenOptions,
) -> Option<(Vec<String>, String)> {
    if depth > MAX_TYPE_DEPTH {
        return None;
    }
    let parsed: syn::Type = syn::parse_str(ty).ok()?;
    map_kani_syn_type(name, &parsed, depth, crate_ident, opts)
}

fn map_kani_syn_type(
    name: &str,
    ty: &syn::Type,
    depth: usize,
    crate_ident: &str,
    opts: &CodegenOptions,
) -> Option<(Vec<String>, String)> {
    if depth > MAX_TYPE_DEPTH {
        return None;
    }
    let ident = sanitize_ident(name);
    match ty {
        syn::Type::Paren(p) => map_kani_syn_type(name, &p.elem, depth + 1, crate_ident, opts),
        syn::Type::Reference(r) => {
            let is_mut = r.mutability.is_some();
            if is_str_type(&r.elem) {
                return None;
            }
            if let syn::Type::Slice(s) = &*r.elem
                && is_kani_value_type(&s.elem, depth + 1, opts)
            {
                let elem_str = resolve_crate_type(&s.elem, crate_ident);
                let buf = format!("__buf_{ident}");
                let len = format!("__len_{ident}");
                let decls = if is_mut {
                    vec![
                        format!("let mut {buf}: [{elem_str}; 8] = kani::any();"),
                        format!("let {len}: usize = kani::any();"),
                        format!("kani::assume({len} <= 8);"),
                        format!("let {ident}: &mut [{elem_str}] = &mut {buf}[..{len}];"),
                    ]
                } else {
                    vec![
                        format!("let {buf}: [{elem_str}; 8] = kani::any();"),
                        format!("let {len}: usize = kani::any();"),
                        format!("kani::assume({len} <= 8);"),
                        format!("let {ident}: &[{elem_str}] = &{buf}[..{len}];"),
                    ]
                };
                return Some((decls, ident));
            }

            if is_kani_value_type(&r.elem, depth + 1, opts) {
                let inner_str = resolve_crate_type(&r.elem, crate_ident);
                let val_ident = format!("__val_{ident}");
                return if is_mut {
                    Some((
                        vec![
                            format!("let mut {val_ident}: {inner_str} = kani::any();"),
                            format!("let {ident}: &mut {inner_str} = &mut {val_ident};"),
                        ],
                        format!("&mut *{ident}"),
                    ))
                } else {
                    Some((
                        vec![
                            format!("let {val_ident}: {inner_str} = kani::any();"),
                            format!("let {ident}: &{inner_str} = &{val_ident};"),
                        ],
                        ident,
                    ))
                };
            }
            None
        }
        _ => {
            if let syn::Type::Tuple(t) = ty
                && t.elems.is_empty()
            {
                return Some((vec![format!("let {ident}: () = ();")], ident));
            }
            if is_kani_value_type(ty, depth, opts) {
                let resolved = resolve_crate_type(ty, crate_ident);
                return Some((
                    vec![format!("let {ident}: {resolved} = kani::any();")],
                    ident,
                ));
            }
            None
        }
    }
}

fn is_kani_value_type(ty: &syn::Type, depth: usize, opts: &CodegenOptions) -> bool {
    if depth > MAX_TYPE_DEPTH {
        return false;
    }
    match ty {
        syn::Type::Paren(p) => is_kani_value_type(&p.elem, depth + 1, opts),
        syn::Type::Tuple(t) => t
            .elems
            .iter()
            .all(|e| is_kani_value_type(e, depth + 1, opts)),
        syn::Type::Array(a) => {
            parse_array_len(&a.len).is_some_and(|n| n <= 32)
                && is_kani_value_type(&a.elem, depth + 1, opts)
        }
        syn::Type::Path(tp) if tp.qself.is_none() => {
            let Some(seg) = tp.path.segments.last() else {
                return false;
            };
            let ident_s = seg.ident.to_string();
            if matches!(seg.arguments, syn::PathArguments::None) {
                if tp.path.segments.len() == 1 && is_scalar_type(&ident_s) {
                    return true;
                }
                if ident_s == "str" {
                    return false;
                }
                return opts.arbitrary;
            }
            if let syn::PathArguments::AngleBracketed(ab) = &seg.arguments {
                let args: Vec<&syn::Type> = ab
                    .args
                    .iter()
                    .filter_map(|arg| match arg {
                        syn::GenericArgument::Type(t) => Some(t),
                        _ => None,
                    })
                    .collect();
                match (ident_s.as_str(), args.as_slice()) {
                    ("Option", [inner]) => return is_kani_value_type(inner, depth + 1, opts),
                    ("Result", [ok_ty, err_ty]) => {
                        return is_kani_value_type(ok_ty, depth + 1, opts)
                            && is_kani_value_type(err_ty, depth + 1, opts);
                    }
                    _ => return opts.arbitrary,
                }
            }
            false
        }
        _ => false,
    }
}

fn parse_array_len(expr: &syn::Expr) -> Option<usize> {
    if let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Int(li),
        ..
    }) = expr
    {
        li.base10_parse::<usize>().ok()
    } else {
        None
    }
}

fn is_str_type(ty: &syn::Type) -> bool {
    matches!(
        ty,
        syn::Type::Path(tp) if tp.qself.is_none() && tp.path.is_ident("str")
    )
}

fn resolve_crate_type(ty: &syn::Type, crate_ident: &str) -> String {
    let mut cloned = ty.clone();
    if crate_ident != "crate" {
        let mut rewriter = CratePrefixRewriter { crate_ident };
        rewriter.visit_type_mut(&mut cloned);
    }
    quote!(#cloned).to_string()
}

struct CratePrefixRewriter<'a> {
    crate_ident: &'a str,
}

impl VisitMut for CratePrefixRewriter<'_> {
    fn visit_path_mut(&mut self, node: &mut syn::Path) {
        if node.leading_colon.is_none()
            && let Some(first) = node.segments.first_mut()
            && first.ident == "crate"
        {
            first.ident = syn::Ident::new(self.crate_ident, first.ident.span());
        }
        visit_mut::visit_path_mut(self, node);
    }
}

fn is_scalar_type(compact: &str) -> bool {
    matches!(
        compact,
        "bool"
            | "char"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
    )
}

fn lower_contract_expr(
    raw: &str,
    allow_old: bool,
    rename_ret_to_result: bool,
    rename_self_to_dunder: bool,
    old_bindings: &mut Vec<(String, String)>,
    seen_old: &mut Vec<(String, String)>,
) -> Result<String, String> {
    let empty_renames = BTreeMap::new();
    lower_contract_expr_with_renames(
        raw,
        allow_old,
        rename_ret_to_result,
        rename_self_to_dunder,
        &empty_renames,
        old_bindings,
        seen_old,
    )
}

fn lower_contract_expr_with_renames(
    raw: &str,
    allow_old: bool,
    rename_ret_to_result: bool,
    rename_self_to_dunder: bool,
    param_renames: &BTreeMap<String, String>,
    old_bindings: &mut Vec<(String, String)>,
    seen_old: &mut Vec<(String, String)>,
) -> Result<String, String> {
    let ts: TokenStream = raw
        .parse()
        .map_err(|e| format!("failed tokenizing `{raw}`: {e}"))?;
    let rewritten = rewrite_implication_bounded(ts, 0)?;
    let mut expr: syn::Expr =
        syn::parse2(rewritten).map_err(|e| format!("failed parsing `{raw}`: {e}"))?;

    if rename_self_to_dunder {
        let mut self_renamer = SelfRenamer;
        self_renamer.visit_expr_mut(&mut expr);
    }

    if !param_renames.is_empty() {
        let mut param_renamer = ParamRenamer { map: param_renames };
        param_renamer.visit_expr_mut(&mut expr);
    }

    if allow_old {
        let mut old_visitor = OldLowerer {
            bindings: old_bindings,
            seen: seen_old,
            err: None,
        };
        old_visitor.visit_expr_mut(&mut expr);
        if let Some(e) = old_visitor.err {
            return Err(e);
        }
    }

    if rename_ret_to_result {
        let mut ret_renamer = RetRenamer;
        ret_renamer.visit_expr_mut(&mut expr);
    }

    Ok(quote!(#expr).to_string())
}

fn rewrite_implication_bounded(tokens: TokenStream, depth: usize) -> Result<TokenStream, String> {
    rewrite_implication_bounded_impl(tokens, depth, true)
}

fn rewrite_implication_bounded_impl(
    tokens: TokenStream,
    depth: usize,
    allow_fat_arrow: bool,
) -> Result<TokenStream, String> {
    if depth > MAX_DEPTH {
        return Err("expression nesting exceeds maximum depth (64)".to_owned());
    }
    let tts: Vec<TokenTree> = tokens.into_iter().collect();
    if allow_fat_arrow {
        for i in 0..tts.len() {
            if let TokenTree::Punct(p) = &tts[i]
                && p.as_char() == '='
                && p.spacing() == Spacing::Joint
                && matches!(tts.get(i + 1), Some(TokenTree::Punct(q)) if q.as_char() == '>')
            {
                let lhs_raw: TokenStream = tts[..i].iter().cloned().collect();
                let rhs_raw: TokenStream = tts[i + 2..].iter().cloned().collect();
                if lhs_raw.is_empty() || rhs_raw.is_empty() {
                    return Err("malformed `=>` implication".to_owned());
                }
                let lhs = rewrite_implication_bounded_impl(lhs_raw, depth + 1, true)?;
                let rhs = rewrite_implication_bounded_impl(rhs_raw, depth + 1, true)?;
                return Ok(quote! { (!(#lhs) || (#rhs)) });
            }
        }
    }
    let mut out = TokenStream::new();
    let mut i = 0;
    while i < tts.len() {
        if is_implies_call(&tts, i)
            && let Some(TokenTree::Group(g)) = tts.get(i + 1)
        {
            let (lhs_raw, rhs_raw) = split_implies_args(g.stream())?;
            let lhs = rewrite_implication_bounded_impl(lhs_raw, depth + 1, true)?;
            let rhs = rewrite_implication_bounded_impl(rhs_raw, depth + 1, true)?;
            out.extend(quote! { (!(#lhs) || (#rhs)) });
            i += 2;
            continue;
        }
        match &tts[i] {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis => {
                let inner = rewrite_implication_bounded_impl(g.stream(), depth + 1, true)?;
                let mut rebuilt = Group::new(Delimiter::Parenthesis, inner);
                rebuilt.set_span(g.span());
                out.extend(std::iter::once(TokenTree::Group(rebuilt)));
            }
            TokenTree::Group(g)
                if matches!(g.delimiter(), Delimiter::Bracket | Delimiter::Brace) =>
            {
                let inner = rewrite_implication_bounded_impl(g.stream(), depth + 1, false)?;
                let mut rebuilt = Group::new(g.delimiter(), inner);
                rebuilt.set_span(g.span());
                out.extend(std::iter::once(TokenTree::Group(rebuilt)));
            }
            other => out.extend(std::iter::once(other.clone())),
        }
        i += 1;
    }
    Ok(out)
}

fn is_implies_call(tts: &[TokenTree], i: usize) -> bool {
    let TokenTree::Ident(id) = &tts[i] else {
        return false;
    };
    if id != "implies" {
        return false;
    }
    if i > 0
        && let TokenTree::Punct(prev) = &tts[i - 1]
        && matches!(prev.as_char(), '.' | ':')
    {
        return false;
    }
    matches!(
        tts.get(i + 1),
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis
    )
}

fn split_implies_args(stream: TokenStream) -> Result<(TokenStream, TokenStream), String> {
    let mut lhs = TokenStream::new();
    let mut rhs = TokenStream::new();
    let mut found_comma = false;
    for tt in stream {
        if let TokenTree::Punct(ref p) = tt
            && p.as_char() == ','
        {
            if found_comma {
                return Err("`implies(a, b)` expects exactly two arguments".to_owned());
            }
            found_comma = true;
            continue;
        }
        if found_comma {
            rhs.extend(std::iter::once(tt));
        } else {
            lhs.extend(std::iter::once(tt));
        }
    }
    if !found_comma || lhs.is_empty() || rhs.is_empty() {
        return Err("`implies(a, b)` expects two non-empty arguments".to_owned());
    }
    Ok((lhs, rhs))
}

struct OldLowerer<'a> {
    bindings: &'a mut Vec<(String, String)>,
    seen: &'a mut Vec<(String, String)>,
    err: Option<String>,
}

impl VisitMut for OldLowerer<'_> {
    fn visit_expr_mut(&mut self, node: &mut syn::Expr) {
        if self.err.is_some() {
            return;
        }
        if let syn::Expr::Call(call) = node
            && matches!(
                &*call.func,
                syn::Expr::Path(p) if p.qself.is_none() && p.path.is_ident("old")
            )
        {
            if call.args.len() != 1 {
                self.err = Some("`old(...)` expects one argument".to_owned());
                return;
            }
            let arg = &call.args[0];
            let rendered = quote!(#arg).to_string();
            let ident = if let Some((_, existing)) = self.seen.iter().find(|(k, _)| k == &rendered)
            {
                existing.clone()
            } else {
                let name = format!("__rattle_old_{}", self.bindings.len());
                self.bindings.push((name.clone(), rendered.clone()));
                self.seen.push((rendered, name.clone()));
                name
            };
            let id = syn::Ident::new(&ident, proc_macro2::Span::call_site());
            *node = syn::parse_quote!(#id);
            return;
        }
        visit_mut::visit_expr_mut(self, node);
    }
}

struct SelfRenamer;

impl VisitMut for SelfRenamer {
    fn visit_expr_path_mut(&mut self, node: &mut syn::ExprPath) {
        if node.qself.is_none() && node.path.is_ident("self") {
            node.path.segments[0].ident =
                syn::Ident::new("__self", node.path.segments[0].ident.span());
        }
    }

    fn visit_expr_field_mut(&mut self, node: &mut syn::ExprField) {
        self.visit_expr_mut(&mut node.base);
    }
}

struct ParamRenamer<'a> {
    map: &'a BTreeMap<String, String>,
}

impl VisitMut for ParamRenamer<'_> {
    fn visit_expr_path_mut(&mut self, node: &mut syn::ExprPath) {
        if node.qself.is_none()
            && node.path.leading_colon.is_none()
            && node.path.segments.len() == 1
            && node.path.segments[0].arguments.is_empty()
        {
            let name = node.path.segments[0].ident.to_string();
            if let Some(new_name) = self.map.get(&name) {
                node.path.segments[0].ident =
                    syn::Ident::new(new_name, node.path.segments[0].ident.span());
            }
        }
    }

    fn visit_expr_field_mut(&mut self, node: &mut syn::ExprField) {
        self.visit_expr_mut(&mut node.base);
    }

    fn visit_expr_method_call_mut(&mut self, node: &mut syn::ExprMethodCall) {
        self.visit_expr_mut(&mut node.receiver);
        for arg in &mut node.args {
            self.visit_expr_mut(arg);
        }
    }
}

struct RetRenamer;

impl VisitMut for RetRenamer {
    fn visit_expr_path_mut(&mut self, node: &mut syn::ExprPath) {
        if node.qself.is_none() && node.path.is_ident("ret") {
            node.path.segments[0].ident =
                syn::Ident::new("result", node.path.segments[0].ident.span());
        }
    }

    fn visit_expr_field_mut(&mut self, node: &mut syn::ExprField) {
        // Rename receiver `ret.foo` -> `result.foo`, never `.ret` field name.
        self.visit_expr_mut(&mut node.base);
    }
}

#[allow(dead_code)]
fn _keep_visit_trait<T: Visit<'static>>() {}

/// Generates a standalone Verus (`verus! { ... }`) proof module from a `ContractManifest`.
#[allow(dead_code)]
pub fn generate_verus_module(
    manifest: &ContractManifest,
    crate_name: &str,
    include_private: bool,
) -> Result<GeneratedSuite, String> {
    generate_verus_module_with_options(
        manifest,
        crate_name,
        include_private,
        &CodegenOptions::default(),
    )
}

/// Generates a standalone Verus (`verus! { ... }`) proof module with configurable options.
pub fn generate_verus_module_with_options(
    manifest: &ContractManifest,
    crate_name: &str,
    include_private: bool,
    opts: &CodegenOptions,
) -> Result<GeneratedSuite, String> {
    let crate_ident = ensure_resolved_crate_name(crate_name)?;
    let mut file_cache: BTreeMap<PathBuf, Option<syn::File>> = BTreeMap::new();
    let mut spec_fns_code = String::new();
    let mut emitted_spec_fns = BTreeSet::new();

    for item in &manifest.items {
        if !matches!(item.kind, ItemKind::Fn | ItemKind::Method) {
            continue;
        }
        let full_path = resolve_manifest_source_path(&manifest.workspace_root, &item.file);
        if let std::collections::btree_map::Entry::Vacant(entry) = file_cache.entry(full_path) {
            let parsed = read_to_string_bounded(entry.key(), MAX_SOURCE_BYTES)
                .ok()
                .and_then(|src| syn::parse_file(&src).ok());
            if let Some(ref ast) = parsed {
                collect_verus_spec_fns(ast, &mut emitted_spec_fns, &mut spec_fns_code);
            }
            entry.insert(parsed);
        }
    }

    let mut body = String::new();
    let mut skipped_notes = Vec::new();
    let mut used_names = BTreeSet::new();
    let mut generated = 0usize;
    let mut skipped = 0usize;
    let mut harnesses = Vec::new();

    for item in &manifest.items {
        if !matches!(item.kind, ItemKind::Fn | ItemKind::Method)
            || item.status != ContractStatus::Contracted
        {
            continue;
        }
        if !include_private && item.visibility != Visibility::Pub {
            continue;
        }

        if let Some(reason) = verus_item_skip_reason(item, opts) {
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: None,
                skip_reason: Some(reason),
                invariant_checked: false,
                ctor_item_id: None,
            });
            continue;
        }

        let full_path = resolve_manifest_source_path(&manifest.workspace_root, &item.file);
        let parsed_file = file_cache.entry(full_path.clone()).or_insert_with(|| {
            read_to_string_bounded(&full_path, MAX_SOURCE_BYTES)
                .ok()
                .and_then(|src| syn::parse_file(&src).ok())
        });

        let fn_name = item.id.rsplit("::").next().unwrap_or(&item.id);
        let Some(item_fn) = parsed_file
            .as_ref()
            .and_then(|ast| find_item_fn_in_file(ast, fn_name, item.line))
        else {
            let reason = "body unavailable or unsupported in standalone Verus lowering".to_owned();
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: None,
                skip_reason: Some(reason),
                invariant_checked: false,
                ctor_item_id: None,
            });
            continue;
        };

        if !is_verus_pure_block(&item_fn.block) {
            let reason = "body unavailable or unsupported in standalone Verus lowering".to_owned();
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: None,
                skip_reason: Some(reason),
                invariant_checked: false,
                ctor_item_id: None,
            });
            continue;
        }

        let mut req_clauses = Vec::with_capacity(item.requires.len());
        let mut ens_clauses = Vec::with_capacity(item.ensures.len());
        let mut clause_err = None;
        for req in &item.requires {
            match lower_verus_contract_expr(req) {
                Ok(c) => req_clauses.push(c),
                Err(e) => {
                    clause_err = Some(e);
                    break;
                }
            }
        }
        if clause_err.is_none() {
            for ens in &item.ensures {
                match lower_verus_contract_expr(ens) {
                    Ok(c) => ens_clauses.push(c),
                    Err(e) => {
                        clause_err = Some(e);
                        break;
                    }
                }
            }
        }
        if let Some(err) = clause_err {
            let reason = format!("unsupported Verus contract expression ({err})");
            skipped += 1;
            skipped_notes.push(format!("// SKIPPED `{}`: {reason}", item.id));
            harnesses.push(GeneratedHarness {
                item_id: item.id.clone(),
                harness_name: None,
                skip_reason: Some(reason),
                invariant_checked: false,
                ctor_item_id: None,
            });
            continue;
        }

        let verus_fn_name = unique_name(&sanitize_ident(fn_name), &mut used_names);
        let params: Vec<String> = item
            .inputs
            .iter()
            .map(|p| {
                let bound_ty = substitute_type_params(&p.ty, &opts.type_bindings);
                format!("{}: {bound_ty}", p.name)
            })
            .collect();
        let ret_sig = if item.output_ty.trim().is_empty() || item.output_ty.trim() == "()" {
            String::new()
        } else {
            let bound_ret = substitute_type_params(&item.output_ty, &opts.type_bindings);
            format!(" -> (result: {bound_ret})")
        };

        let vis_prefix = if item.visibility == Visibility::Pub {
            "pub "
        } else {
            ""
        };
        let _ = writeln!(
            body,
            "    {vis_prefix}fn {verus_fn_name}({}){ret_sig}",
            params.join(", ")
        );
        if !req_clauses.is_empty() {
            let _ = writeln!(body, "        requires");
            for req in &req_clauses {
                let _ = writeln!(body, "            {req},");
            }
        }
        if !ens_clauses.is_empty() {
            let _ = writeln!(body, "        ensures");
            for ens in &ens_clauses {
                let _ = writeln!(body, "            {ens},");
            }
        }
        let block = &item_fn.block;
        let block_str = quote!(#block).to_string();
        let _ = writeln!(body, "    {block_str}");
        body.push('\n');

        generated += 1;
        harnesses.push(GeneratedHarness {
            item_id: item.id.clone(),
            harness_name: Some(verus_fn_name),
            skip_reason: None,
            invariant_checked: false,
            ctor_item_id: None,
        });
    }

    let mut code = String::new();
    let _ = writeln!(
        code,
        "// Auto-generated by `cargo rattle-contracts verus`. DO NOT EDIT."
    );
    let _ = writeln!(code, "// Source crate: `{crate_ident}`");
    let _ = writeln!(code, "use vstd::prelude::*;\n");
    if !skipped_notes.is_empty() {
        for note in &skipped_notes {
            let _ = writeln!(code, "{note}");
        }
        code.push('\n');
    }
    let _ = writeln!(code, "verus! {{\n");
    if !spec_fns_code.is_empty() {
        code.push_str(&spec_fns_code);
    }
    code.push_str(&body);
    let _ = writeln!(code, "}} // verus!");

    Ok(GeneratedSuite {
        code,
        generated,
        skipped,
        harnesses,
    })
}

fn resolve_manifest_source_path(workspace_root: &str, file: &str) -> PathBuf {
    let p = Path::new(file);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        Path::new(workspace_root).join(p)
    }
}

fn collect_verus_spec_fns(ast: &syn::File, emitted: &mut BTreeSet<String>, out: &mut String) {
    for item in &ast.items {
        let syn::Item::Fn(item_fn) = item else {
            continue;
        };
        if !has_spec_fn_attr(&item_fn.attrs) {
            continue;
        }
        let name = item_fn.sig.ident.to_string();
        if !emitted.insert(name.clone()) {
            continue;
        }
        if item_fn.sig.asyncness.is_some()
            || item_fn.sig.unsafety.is_some()
            || !item_fn.sig.generics.params.is_empty()
        {
            continue;
        }
        if !is_verus_pure_block(&item_fn.block) {
            continue;
        }
        let mut params = Vec::new();
        let mut supported = true;
        for arg in &item_fn.sig.inputs {
            match arg {
                syn::FnArg::Typed(pat_ty) => {
                    if !is_verus_supported_type(&pat_ty.ty, 0) {
                        supported = false;
                        break;
                    }
                    let pat = &pat_ty.pat;
                    let ty = &pat_ty.ty;
                    params.push(quote!(#pat: #ty).to_string());
                }
                syn::FnArg::Receiver(_) => {
                    supported = false;
                    break;
                }
            }
        }
        let ret_str = match &item_fn.sig.output {
            syn::ReturnType::Default => String::new(),
            syn::ReturnType::Type(_, ty) => {
                if !is_verus_supported_type(ty, 0) {
                    supported = false;
                }
                format!(" -> {}", quote!(#ty))
            }
        };
        if !supported {
            continue;
        }
        let vis = match item_fn.vis {
            syn::Visibility::Public(_) => "pub ",
            _ => "",
        };
        let block = &item_fn.block;
        let _ = writeln!(
            out,
            "    {vis}open spec fn {name}({}){ret_str} {}",
            params.join(", "),
            quote!(#block)
        );
        out.push('\n');
    }
}

fn has_spec_fn_attr(attrs: &[syn::Attribute]) -> bool {
    for attr in attrs {
        if attr.path().is_ident("spec_fn") {
            return true;
        }
        if let Some(last) = attr.path().segments.last()
            && last.ident == "spec_fn"
        {
            return true;
        }
        if attr.path().is_ident("cfg_attr") {
            let tokens = quote!(#attr).to_string();
            if tokens.contains("spec_fn") {
                return true;
            }
        }
    }
    false
}

fn find_item_fn_in_file<'a>(
    ast: &'a syn::File,
    fn_name: &str,
    _target_line: usize,
) -> Option<&'a syn::ItemFn> {
    for item in &ast.items {
        if let syn::Item::Fn(item_fn) = item
            && item_fn.sig.ident == fn_name
        {
            return Some(item_fn);
        }
    }
    None
}

fn verus_item_skip_reason(item: &ContractItem, opts: &CodegenOptions) -> Option<String> {
    if item.exempt.is_some() {
        return Some("exempt from verification".to_owned());
    }
    if item.requires.is_empty() && item.ensures.is_empty() {
        return Some("no requires/ensures clauses".to_owned());
    }
    if let Some(reason) = fn_qualifier_skip_reason(&item.signature) {
        return Some(reason.to_owned());
    }
    if item.signature.contains("*const")
        || item.signature.contains("*mut")
        || item.output_ty.contains("*const")
        || item.output_ty.contains("*mut")
    {
        return Some("raw pointers are unsupported in standalone Verus lowering".to_owned());
    }
    if item.signature.contains("impl ") || item.output_ty.contains("impl ") {
        return Some("impl Trait is unsupported in standalone Verus lowering".to_owned());
    }
    if let Some(missing) = missing_generic_bindings(&item.generics, &opts.type_bindings) {
        return Some(format!(
            "generic parameter(s) [{}] require --type-binding T=<Type>",
            missing.join(", ")
        ));
    }
    if item.kind == ItemKind::Method || item.inputs.iter().any(|p| p.is_self) {
        return Some("methods require struct context in standalone Verus lowering".to_owned());
    }
    for p in &item.inputs {
        let bound_ty = substitute_type_params(&p.ty, &opts.type_bindings);
        let Ok(parsed_ty) = syn::parse_str::<syn::Type>(&bound_ty) else {
            return Some(format!("unsupported Verus type ({}: {})", p.name, p.ty));
        };
        if matches!(parsed_ty, syn::Type::Ptr(_)) {
            return Some("raw pointers are unsupported in standalone Verus lowering".to_owned());
        }
        if matches!(parsed_ty, syn::Type::ImplTrait(_)) {
            return Some("impl Trait is unsupported in standalone Verus lowering".to_owned());
        }
        if !is_verus_supported_type(&parsed_ty, 0) {
            return Some(format!("unsupported Verus type ({}: {})", p.name, p.ty));
        }
    }
    if !item.output_ty.trim().is_empty() && item.output_ty.trim() != "()" {
        let bound_ret = substitute_type_params(&item.output_ty, &opts.type_bindings);
        let Ok(parsed_ret) = syn::parse_str::<syn::Type>(&bound_ret) else {
            return Some(format!(
                "unsupported Verus return type ({})",
                item.output_ty
            ));
        };
        if matches!(parsed_ret, syn::Type::Ptr(_)) {
            return Some("raw pointers are unsupported in standalone Verus lowering".to_owned());
        }
        if matches!(parsed_ret, syn::Type::ImplTrait(_)) {
            return Some("impl Trait is unsupported in standalone Verus lowering".to_owned());
        }
        if !is_verus_supported_type(&parsed_ret, 0) {
            return Some(format!(
                "unsupported Verus return type ({})",
                item.output_ty
            ));
        }
    }
    None
}

fn is_verus_supported_type(ty: &syn::Type, depth: usize) -> bool {
    if depth > MAX_TYPE_DEPTH {
        return false;
    }
    match ty {
        syn::Type::Paren(p) => is_verus_supported_type(&p.elem, depth + 1),
        syn::Type::Group(g) => is_verus_supported_type(&g.elem, depth + 1),
        syn::Type::Reference(r) => is_verus_supported_type(&r.elem, depth + 1),
        syn::Type::Tuple(t) => t
            .elems
            .iter()
            .all(|e| is_verus_supported_type(e, depth + 1)),
        syn::Type::Array(a) => is_verus_supported_type(&a.elem, depth + 1),
        syn::Type::Path(tp) => {
            if tp.qself.is_some() {
                return false;
            }
            let Some(seg) = tp.path.segments.last() else {
                return false;
            };
            let ident = seg.ident.to_string();
            if tp.path.segments.len() == 1
                && matches!(
                    ident.as_str(),
                    "bool"
                        | "u8"
                        | "u16"
                        | "u32"
                        | "u64"
                        | "u128"
                        | "usize"
                        | "i8"
                        | "i16"
                        | "i32"
                        | "i64"
                        | "i128"
                        | "isize"
                        | "char"
                )
                && matches!(seg.arguments, syn::PathArguments::None)
            {
                return true;
            }
            if matches!(ident.as_str(), "Option" | "Vec" | "Seq" | "Set")
                && let syn::PathArguments::AngleBracketed(ab) = &seg.arguments
                && ab.args.len() == 1
                && let Some(syn::GenericArgument::Type(inner)) = ab.args.first()
            {
                return is_verus_supported_type(inner, depth + 1);
            }
            if matches!(ident.as_str(), "Result" | "Map")
                && let syn::PathArguments::AngleBracketed(ab) = &seg.arguments
                && ab.args.len() == 2
            {
                let mut iter = ab.args.iter();
                if let (Some(syn::GenericArgument::Type(a)), Some(syn::GenericArgument::Type(b))) =
                    (iter.next(), iter.next())
                {
                    return is_verus_supported_type(a, depth + 1)
                        && is_verus_supported_type(b, depth + 1);
                }
            }
            false
        }
        _ => false,
    }
}

struct VerusBodyChecker {
    pure: bool,
}

impl<'ast> Visit<'ast> for VerusBodyChecker {
    fn visit_stmt(&mut self, node: &'ast syn::Stmt) {
        if !self.pure {
            return;
        }
        if matches!(node, syn::Stmt::Item(_)) {
            self.pure = false;
            return;
        }
        syn::visit::visit_stmt(self, node);
    }

    fn visit_expr(&mut self, node: &'ast syn::Expr) {
        if !self.pure {
            return;
        }
        match node {
            syn::Expr::Unsafe(_)
            | syn::Expr::Macro(_)
            | syn::Expr::While(_)
            | syn::Expr::ForLoop(_)
            | syn::Expr::Loop(_)
            | syn::Expr::Await(_)
            | syn::Expr::Yield(_)
            | syn::Expr::Try(_)
            | syn::Expr::Closure(_)
            | syn::Expr::Async(_)
            | syn::Expr::Const(_) => {
                self.pure = false;
            }
            syn::Expr::Call(call) => {
                if let syn::Expr::Path(ep) = &*call.func
                    && let Some(seg) = ep.path.segments.last()
                    && matches!(seg.ident.to_string().as_str(), "admit" | "assume")
                {
                    self.pure = false;
                    return;
                }
                syn::visit::visit_expr(self, node);
            }
            _ => syn::visit::visit_expr(self, node),
        }
    }

    fn visit_type(&mut self, node: &'ast syn::Type) {
        if !self.pure {
            return;
        }
        if matches!(
            node,
            syn::Type::Ptr(_) | syn::Type::ImplTrait(_) | syn::Type::BareFn(_)
        ) {
            self.pure = false;
            return;
        }
        syn::visit::visit_type(self, node);
    }
}

fn is_verus_pure_block(block: &syn::Block) -> bool {
    let mut checker = VerusBodyChecker { pure: true };
    checker.visit_block(block);
    checker.pure
}

struct VerusOldRewriter;

impl VisitMut for VerusOldRewriter {
    fn visit_expr_mut(&mut self, expr: &mut syn::Expr) {
        visit_mut::visit_expr_mut(self, expr);
        let syn::Expr::Call(call) = expr else {
            return;
        };
        let syn::Expr::Path(func_path) = &*call.func else {
            return;
        };
        if func_path.qself.is_some() || !func_path.path.is_ident("old") || call.args.len() != 1 {
            return;
        }
        let arg = &call.args[0];
        if let Some((old_self_call, members)) = split_self_field_chain(arg) {
            let mut rebuilt = old_self_call;
            for member in members {
                rebuilt = syn::Expr::Field(syn::ExprField {
                    attrs: Vec::new(),
                    base: Box::new(rebuilt),
                    dot_token: Default::default(),
                    member,
                });
            }
            *expr = rebuilt;
        }
    }
}

fn split_self_field_chain(expr: &syn::Expr) -> Option<(syn::Expr, Vec<syn::Member>)> {
    let mut members = Vec::new();
    let mut cur = expr;
    while let syn::Expr::Field(ef) = cur {
        members.push(ef.member.clone());
        cur = &ef.base;
    }
    if members.is_empty() {
        return None;
    }
    if let syn::Expr::Path(ep) = cur
        && ep.qself.is_none()
        && ep.path.is_ident("self")
    {
        members.reverse();
        let old_self: syn::Expr = syn::parse_quote!(old(self));
        return Some((old_self, members));
    }
    None
}

fn lower_verus_contract_expr(raw: &str) -> Result<String, String> {
    let ts: TokenStream = raw
        .parse()
        .map_err(|e| format!("failed tokenizing `{raw}`: {e}"))?;
    let sentinel_ts = rewrite_verus_implies_to_sentinel(ts, 0, true)?;
    let mut expr: syn::Expr =
        syn::parse2(sentinel_ts).map_err(|e| format!("failed parsing `{raw}`: {e}"))?;

    let mut old_rewriter = VerusOldRewriter;
    old_rewriter.visit_expr_mut(&mut expr);

    let mut ret_renamer = RetRenamer;
    ret_renamer.visit_expr_mut(&mut expr);

    let lowered_ts = replace_verus_implies_sentinel(quote!(#expr), 0)?;
    Ok(lowered_ts
        .to_string()
        .replace("__rattle_verus_implies_arrow__", "==>"))
}

fn rewrite_verus_implies_to_sentinel(
    tokens: TokenStream,
    depth: usize,
    allow_fat_arrow: bool,
) -> Result<TokenStream, String> {
    if depth > MAX_DEPTH {
        return Err("expression nesting exceeds maximum depth (64)".to_owned());
    }
    let tts: Vec<TokenTree> = tokens.into_iter().collect();
    if allow_fat_arrow {
        for i in 0..tts.len() {
            if let TokenTree::Punct(p) = &tts[i]
                && p.as_char() == '='
                && p.spacing() == Spacing::Joint
                && matches!(tts.get(i + 1), Some(TokenTree::Punct(q)) if q.as_char() == '>')
            {
                let lhs_raw: TokenStream = tts[..i].iter().cloned().collect();
                let rhs_raw: TokenStream = tts[i + 2..].iter().cloned().collect();
                if lhs_raw.is_empty() || rhs_raw.is_empty() {
                    return Err("malformed `=>` implication".to_owned());
                }
                let lhs = rewrite_verus_implies_to_sentinel(lhs_raw, depth + 1, true)?;
                let rhs = rewrite_verus_implies_to_sentinel(rhs_raw, depth + 1, true)?;
                return Ok(quote! { __rattle_verus_implies__(#lhs, #rhs) });
            }
        }
    }
    let mut out = TokenStream::new();
    let mut i = 0;
    while i < tts.len() {
        if is_implies_call(&tts, i)
            && let Some(TokenTree::Group(g)) = tts.get(i + 1)
        {
            let (lhs_raw, rhs_raw) = split_implies_args(g.stream())?;
            let lhs = rewrite_verus_implies_to_sentinel(lhs_raw, depth + 1, true)?;
            let rhs = rewrite_verus_implies_to_sentinel(rhs_raw, depth + 1, true)?;
            out.extend(quote! { __rattle_verus_implies__(#lhs, #rhs) });
            i += 2;
            continue;
        }
        match &tts[i] {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis => {
                let inner = rewrite_verus_implies_to_sentinel(g.stream(), depth + 1, true)?;
                let mut rebuilt = Group::new(Delimiter::Parenthesis, inner);
                rebuilt.set_span(g.span());
                out.extend(std::iter::once(TokenTree::Group(rebuilt)));
            }
            TokenTree::Group(g)
                if matches!(g.delimiter(), Delimiter::Bracket | Delimiter::Brace) =>
            {
                let inner = rewrite_verus_implies_to_sentinel(g.stream(), depth + 1, false)?;
                let mut rebuilt = Group::new(g.delimiter(), inner);
                rebuilt.set_span(g.span());
                out.extend(std::iter::once(TokenTree::Group(rebuilt)));
            }
            other => out.extend(std::iter::once(other.clone())),
        }
        i += 1;
    }
    Ok(out)
}

fn replace_verus_implies_sentinel(
    tokens: TokenStream,
    depth: usize,
) -> Result<TokenStream, String> {
    if depth > MAX_DEPTH {
        return Err("expression nesting exceeds maximum depth (64)".to_owned());
    }
    let tts: Vec<TokenTree> = tokens.into_iter().collect();
    let mut out = TokenStream::new();
    let mut i = 0;
    while i < tts.len() {
        if let TokenTree::Ident(id) = &tts[i]
            && id == "__rattle_verus_implies__"
            && let Some(TokenTree::Group(g)) = tts.get(i + 1)
            && g.delimiter() == Delimiter::Parenthesis
        {
            let (lhs_raw, rhs_raw) = split_implies_args(g.stream())?;
            let lhs = replace_verus_implies_sentinel(lhs_raw, depth + 1)?;
            let rhs = replace_verus_implies_sentinel(rhs_raw, depth + 1)?;
            out.extend(quote! { ((#lhs) __rattle_verus_implies_arrow__ (#rhs)) });
            i += 2;
            continue;
        }
        match &tts[i] {
            TokenTree::Group(g) => {
                let inner = replace_verus_implies_sentinel(g.stream(), depth + 1)?;
                let mut rebuilt = Group::new(g.delimiter(), inner);
                rebuilt.set_span(g.span());
                out.extend(std::iter::once(TokenTree::Group(rebuilt)));
            }
            other => out.extend(std::iter::once(other.clone())),
        }
        i += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattle_ir::{ParamSpec, ProofInfo};

    fn sample_item(
        id: &str,
        kind: ItemKind,
        inputs: Vec<(&str, &str)>,
        output_ty: &str,
        requires: &[&str],
        ensures: &[&str],
    ) -> ContractItem {
        ContractItem {
            id: id.to_owned(),
            kind,
            visibility: Visibility::Pub,
            file: "src/lib.rs".to_owned(),
            line: 1,
            signature: format!("pub fn {id}()"),
            status: ContractStatus::Contracted,
            opaque: false,
            generics: Vec::new(),
            inputs: inputs
                .into_iter()
                .map(|(n, t)| ParamSpec {
                    name: n.to_owned(),
                    ty: t.to_owned(),
                    is_self: n == "self",
                    is_ref: t.starts_with('&'),
                    is_mut_ref: t.starts_with("&mut"),
                })
                .collect(),
            output_ty: output_ty.to_owned(),
            calls: Vec::new(),
            unconstrained_inputs: Vec::new(),
            constrains_output: true,
            exit_points: 1,
            requires: requires.iter().map(|s| (*s).to_owned()).collect(),
            ensures: ensures.iter().map(|s| (*s).to_owned()).collect(),
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: "abc".to_owned(),
            proof: ProofInfo::default(),
        }
    }

    fn sample_free_fn(
        id: &str,
        inputs: Vec<(&str, &str)>,
        requires: &[&str],
        ensures: &[&str],
    ) -> ContractItem {
        sample_item(id, ItemKind::Fn, inputs, "u16", requires, ensures)
    }

    fn sample_struct_with_invariant(id: &str, inv: &str) -> ContractItem {
        ContractItem {
            id: id.to_owned(),
            kind: ItemKind::Struct,
            visibility: Visibility::Pub,
            file: "src/lib.rs".to_owned(),
            line: 1,
            signature: format!("struct {id}"),
            status: ContractStatus::Contracted,
            opaque: false,
            generics: Vec::new(),
            inputs: Vec::new(),
            output_ty: String::new(),
            calls: Vec::new(),
            unconstrained_inputs: Vec::new(),
            constrains_output: false,
            exit_points: 0,
            requires: Vec::new(),
            ensures: Vec::new(),
            invariants: vec![inv.to_owned()],
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: "def".to_owned(),
            proof: ProofInfo::default(),
        }
    }

    #[test]
    fn generates_valid_proptest_and_kani_with_lowering_and_skips() {
        let items = vec![
            sample_free_fn(
                "src::lib::adc_to_mv",
                vec![("raw", "u16")],
                &["raw <= 4095"],
                &["ret <= 3300", "raw == 0 => ret == 0"],
            ),
            sample_free_fn(
                "src::lib::slice_sum",
                vec![("vals", "&[u32]"), ("tag", "&str")],
                &[],
                &["ret >= 0"],
            ),
            sample_free_fn(
                "src::lib::needs_self",
                vec![("self", "&self")],
                &[],
                &["ret > 0"],
            ),
            sample_free_fn(
                "src::lib::custom_arg",
                vec![("cfg", "MyConfig")],
                &[],
                &["ret > 0"],
            ),
        ];
        let manifest = ContractManifest::new(".", items, 0, 0);

        let pt = generate_proptest_suite(&manifest, "my-crate", false).expect("proptest");
        assert_eq!(pt.generated, 2);
        assert_eq!(pt.skipped, 2);
        assert!(pt.code.contains("my_crate::adc_to_mv(raw)"));
        assert!(pt.code.contains("my_crate::slice_sum(&vals, &tag)"));
        assert!(pt.code.contains("proptest::collection::vec"));
        assert!(pt.code.contains("SKIPPED `src::lib::needs_self`"));
        assert!(pt.code.contains("no compatible constructor"));
        assert!(pt.code.contains("SKIPPED `src::lib::custom_arg`"));
        assert!(
            pt.code.contains("!(raw == 0) || (ret == 0)")
                || pt.code.contains("! (raw == 0) || (ret == 0)"),
            "{}",
            pt.code
        );

        let kani = generate_kani_harnesses(&manifest, "my-crate", false).expect("kani");
        assert_eq!(kani.generated, 1);
        assert_eq!(kani.skipped, 3); // slice_sum has &str, needs_self, custom_arg
        assert_eq!(kani.harnesses.len(), 4);
        assert_eq!(
            kani.harnesses[0].harness_name.as_deref(),
            Some("verify_src_lib_adc_to_mv")
        );
        assert!(kani.harnesses[0].skip_reason.is_none());
        assert!(kani.harnesses[1].skip_reason.is_some());
        assert!(kani.code.contains("#[kani::proof]"));
        assert!(
            kani.code
                .contains("kani::cover!(true, \"rattle_post_reachable\");")
        );
        assert!(kani.code.contains("kani::assume(raw <= 4095)"));
        assert!(
            kani.code
                .contains("#[kani::ensures(|result| result <= 3300)]")
        );
    }

    #[test]
    fn generates_constructor_backed_self_methods_for_proptest_and_kani() {
        let items = vec![
            sample_struct_with_invariant("src::lib::Account", "self.balance <= self.credit_limit"),
            sample_item(
                "src::lib::Account::new",
                ItemKind::Method,
                vec![("initial", "u64"), ("credit_limit", "u64")],
                "Result<Self, &'static str>",
                &["credit_limit > 0"],
                &["ret.is_ok() => (ret.as_ref().unwrap().balance == initial)"],
            ),
            sample_item(
                "src::lib::Account::withdraw",
                ItemKind::Method,
                vec![("self", "&mut self"), ("amount", "u64")],
                "Result<(), &'static str>",
                &["amount > 0"],
                &["ret.is_ok() => (self.balance == old(self.balance) - amount)"],
            ),
            sample_item(
                "src::lib::Orphan::ping",
                ItemKind::Method,
                vec![("self", "&self")],
                "bool",
                &[],
                &["ret"],
            ),
        ];
        let manifest = ContractManifest::new(".", items, 0, 0);

        let pt = generate_proptest_suite(&manifest, "bank", false).expect("proptest");
        assert_eq!(pt.generated, 2);
        assert_eq!(pt.skipped, 1);
        assert!(
            pt.code
                .contains("bank::Account::new(ctor_initial, ctor_credit_limit)")
        );
        assert!(
            pt.code
                .contains("proptest::prop_assume!(ctor_credit_limit > 0);")
        );
        assert!(pt.code.contains("Err(_) => return Ok(()),"));
        assert!(pt.code.contains("let mut __self = match"));
        assert!(pt.code.contains("__self . balance") || pt.code.contains("__self.balance"));
        assert!(pt.code.contains("let ret = __self.withdraw(amount);"));
        assert!(
            pt.code
                .contains("::rattle_contracts::Invariant::check_invariant(&__self)")
        );
        assert!(
            pt.code
                .contains("SKIPPED `src::lib::Orphan::ping`: no compatible constructor")
        );

        let kani = generate_kani_harnesses(&manifest, "bank", false).expect("kani");
        assert_eq!(kani.generated, 2);
        assert_eq!(kani.skipped, 1);
        assert_eq!(kani.harnesses.len(), 3);
        let withdraw_h = kani
            .harnesses
            .iter()
            .find(|h| h.item_id == "src::lib::Account::withdraw")
            .expect("withdraw harness");
        assert!(withdraw_h.invariant_checked);
        assert_eq!(
            withdraw_h.ctor_item_id.as_deref(),
            Some("src::lib::Account::new")
        );
        assert!(
            kani.code
                .contains("let ctor_credit_limit: u64 = kani::any();")
        );
        assert!(kani.code.contains("kani::assume(ctor_credit_limit > 0);"));
        assert!(
            kani.code
                .contains("bank::Account::new(ctor_initial, ctor_credit_limit)")
        );
        assert!(kani.code.contains("Err(_) => return,"));
        assert!(kani.code.contains("let ret = __self.withdraw(amount);"));
        assert!(
            kani.code
                .contains("::rattle_contracts::Invariant::check_invariant(&__self)")
        );
    }

    #[test]
    fn generates_expanded_types_tuples_arrays_results_collections_and_refs() {
        let items = vec![
            sample_free_fn(
                "src::lib::tuple_and_array",
                vec![
                    ("pair", "(u16, bool)"),
                    ("arr", "[u8; 4]"),
                    ("res", "Result<u32, u8>"),
                    ("opt", "Option<u16>"),
                    ("r_ref", "&u32"),
                    ("r_mut", "&mut u16"),
                ],
                &[],
                &["ret >= 0"],
            ),
            sample_free_fn(
                "src::lib::collections_fn",
                vec![
                    ("bs", "BTreeSet<u16>"),
                    ("hs", "HashSet<u16>"),
                    ("bm", "BTreeMap<u16, u32>"),
                    ("hm", "HashMap<u16, u32>"),
                ],
                &[],
                &["ret >= 0"],
            ),
        ];
        let manifest = ContractManifest::new(".", items, 0, 0);

        let pt = generate_proptest_suite(&manifest, "my_crate", false).expect("proptest");
        assert_eq!(pt.generated, 2);
        assert_eq!(pt.skipped, 0);
        assert!(pt.code.contains("proptest::array::uniform4"));
        assert!(pt.code.contains("proptest::prop_oneof!"));
        assert!(pt.code.contains("proptest::option::of"));
        assert!(pt.code.contains("proptest::collection::btree_set"));
        assert!(pt.code.contains("proptest::collection::hash_set"));
        assert!(pt.code.contains("proptest::collection::btree_map"));
        assert!(pt.code.contains("proptest::collection::hash_map"));
        assert!(pt.code.contains("let mut r_mut = r_mut;"));
        assert!(pt.code.contains("&r_ref"));
        assert!(pt.code.contains("&mut r_mut"));

        let kani = generate_kani_harnesses(&manifest, "my_crate", false).expect("kani");
        assert_eq!(kani.generated, 1);
        assert_eq!(kani.skipped, 1);
        assert!(
            kani.code.contains("let pair: (u16 , bool) = kani::any();")
                || kani.code.contains("let pair: (u16, bool) = kani::any();")
        );
        assert!(kani.code.contains("Option < u16 >") || kani.code.contains("Option<u16>"));
        assert!(kani.code.contains("Result < u32 , u8 >") || kani.code.contains("Result<u32, u8>"));
    }

    #[test]
    fn respects_arbitrary_and_type_bindings_options() {
        let mut generic_item = sample_free_fn(
            "src::lib::identity",
            vec![("val", "T")],
            &[],
            &["ret == val"],
        );
        generic_item.generics = vec!["T".to_owned()];
        generic_item.signature = "pub fn identity<T>(val: T) -> T".to_owned();

        let custom_item = sample_free_fn(
            "src::lib::process_cfg",
            vec![("cfg", "MyConfig")],
            &[],
            &["ret > 0"],
        );

        let manifest = ContractManifest::new(".", vec![generic_item, custom_item], 0, 0);

        let skipped = generate_proptest_suite_with_options(
            &manifest,
            "my_crate",
            false,
            &CodegenOptions::default(),
        )
        .expect("default");
        assert_eq!(skipped.generated, 0);
        assert_eq!(skipped.skipped, 2);
        assert!(skipped.code.contains("require --type-binding T=<Type>"));

        let mut bindings = BTreeMap::new();
        bindings.insert("T".to_owned(), "u32".to_owned());
        let opts = CodegenOptions {
            arbitrary: true,
            type_bindings: bindings,
            unwind: Some(4),
        };

        let pt = generate_proptest_suite_with_options(&manifest, "my_crate", false, &opts)
            .expect("proptest with opts");
        assert_eq!(pt.generated, 2);
        assert_eq!(pt.skipped, 0);
        assert!(pt.code.contains("fn any_arbitrary<"));
        assert!(pt.code.contains("arbitrary::Unstructured::new"));
        assert!(pt.code.contains("any_arbitrary::<MyConfig>()"));
        assert!(pt.code.contains("my_crate::identity::<u32>(val)"));

        let kani = generate_kani_harnesses_with_options(&manifest, "my_crate", false, &opts)
            .expect("kani with opts");
        assert_eq!(kani.generated, 2);
        assert_eq!(kani.skipped, 0);
        assert!(kani.code.contains("#[kani::unwind(4)]"));
        assert!(
            kani.code
                .contains("kani::cover!(true, \"rattle_post_reachable\");")
        );
        assert!(kani.code.contains("let cfg: MyConfig = kani::any();"));
        assert!(kani.code.contains("my_crate::identity::<u32>(val)"));

        let mut generic_ctor = sample_item(
            "src::lib::Boxed < T >::with_capacity",
            ItemKind::Method,
            vec![("cap", "usize")],
            "Option<Self>",
            &["cap > 0"],
            &["ret.is_some()"],
        );
        generic_ctor.generics = vec!["T".to_owned()];
        let mut generic_method = sample_item(
            "src::lib::Boxed < T >::push",
            ItemKind::Method,
            vec![("self", "&mut self"), ("val", "T")],
            "bool",
            &[],
            &["ret"],
        );
        generic_method.generics = vec!["T".to_owned()];
        generic_method.signature = "pub fn push(&mut self, val: T) -> bool".to_owned();
        let generic_manifest = ContractManifest::new(".", vec![generic_ctor, generic_method], 0, 0);
        let pt_gen =
            generate_proptest_suite_with_options(&generic_manifest, "my_crate", false, &opts)
                .expect("generic self method");
        assert_eq!(pt_gen.generated, 2);
        assert!(
            pt_gen
                .code
                .contains("my_crate::Boxed::<u32>::with_capacity")
        );
        assert!(pt_gen.code.contains("Some(v) => v,"));
        assert!(pt_gen.code.contains("None => return Ok(()),"));
        assert!(pt_gen.code.contains("let ret = __self.push(val);"));
    }

    #[test]
    fn sanitize_handles_keywords_and_digits() {
        assert_eq!(sanitize_ident("type"), "type_arg");
        assert_eq!(sanitize_ident("123abc"), "_123abc");
        assert_eq!(sanitize_ident("a::b-c"), "a_b_c");
    }

    #[test]
    fn old_lowering_deduplicates_and_rejects_deep_nesting() {
        let mut olds = Vec::new();
        let mut seen = Vec::new();
        let out = lower_contract_expr(
            "old(x) + old(x) == ret.foo",
            true,
            true,
            false,
            &mut olds,
            &mut seen,
        )
        .expect("lower");
        assert_eq!(olds.len(), 1);
        assert!(out.contains("result . foo"));
        assert!(out.contains("__rattle_old_0"));

        let deep = format!("{}true{}", "(".repeat(80), ")".repeat(80));
        let err =
            lower_contract_expr(&deep, false, false, false, &mut olds, &mut seen).unwrap_err();
        assert!(err.contains("maximum depth"));
    }

    #[test]
    fn normalizes_mod_segments_in_call_paths() {
        let items = vec![
            sample_free_fn("src::foo::mod::bar", vec![("x", "u16")], &[], &["ret == x"]),
            sample_free_fn("src::mod::top", vec![("x", "u16")], &[], &["ret == x"]),
        ];
        let manifest = ContractManifest::new(".", items, 0, 0);

        let pt = generate_proptest_suite(&manifest, "my_crate", false).expect("proptest");
        assert_eq!(pt.generated, 2);
        assert!(pt.code.contains("my_crate::foo::bar(x)"), "{}", pt.code);
        assert!(pt.code.contains("my_crate::top(x)"), "{}", pt.code);
        assert!(!pt.code.contains("my_crate::foo::mod::bar"), "{}", pt.code);
        assert!(!pt.code.contains("my_crate::mod::top"), "{}", pt.code);

        let kani = generate_kani_harnesses(&manifest, "my_crate", false).expect("kani");
        assert_eq!(kani.generated, 2);
        assert!(kani.code.contains("my_crate::foo::bar(x)"), "{}", kani.code);
        assert!(kani.code.contains("my_crate::top(x)"), "{}", kani.code);
        assert!(
            !kani.code.contains("my_crate::foo::mod::bar"),
            "{}",
            kani.code
        );
        assert!(!kani.code.contains("my_crate::mod::top"), "{}", kani.code);
    }

    #[test]
    fn lowers_implies_calls_safely_with_nesting_and_ident_boundaries() {
        let mut olds = Vec::new();
        let mut seen = Vec::new();

        let nested = lower_contract_expr(
            "implies(a > 0, implies(b > 0, ret == a + b))",
            false,
            false,
            false,
            &mut olds,
            &mut seen,
        )
        .expect("nested implies");
        assert!(nested.contains("! (a > 0) ||"), "{nested}");
        assert!(nested.contains("! (b > 0) ||"), "{nested}");
        assert!(!nested.contains("implies"), "{nested}");

        let safe_ident = lower_contract_expr(
            "my_implies(a, b) && foo_implies && obj.implies(c, d)",
            false,
            false,
            false,
            &mut olds,
            &mut seen,
        )
        .expect("ident boundary");
        assert!(safe_ident.contains("my_implies (a , b)"), "{safe_ident}");
        assert!(safe_ident.contains("foo_implies"), "{safe_ident}");
        assert!(safe_ident.contains("obj . implies (c , d)"), "{safe_ident}");

        let malformed =
            lower_contract_expr("implies(a)", false, false, false, &mut olds, &mut seen);
        assert!(malformed.is_err());
    }

    #[test]
    fn skips_async_and_unsafe_functions_in_proptest_and_kani() {
        let mut async_fn = sample_free_fn(
            "src::lib::fetch_async",
            vec![("x", "u16")],
            &[],
            &["ret == x"],
        );
        async_fn.signature = "pub async fn fetch_async(x: u16) -> u16".to_owned();

        let mut unsafe_fn = sample_free_fn(
            "src::lib::read_unsafe",
            vec![("x", "u16")],
            &[],
            &["ret == x"],
        );
        unsafe_fn.signature = "pub unsafe fn read_unsafe(x: u16) -> u16".to_owned();

        let mut safe_with_unsafe_cb =
            sample_free_fn("src::lib::safe_fn", vec![("x", "u16")], &[], &["ret == x"]);
        safe_with_unsafe_cb.signature = "pub fn safe_fn(x: u16) -> u16".to_owned();

        let manifest =
            ContractManifest::new(".", vec![async_fn, unsafe_fn, safe_with_unsafe_cb], 0, 0);

        let pt = generate_proptest_suite(&manifest, "my_crate", false).expect("proptest");
        assert_eq!(pt.generated, 1);
        assert_eq!(pt.skipped, 2);
        assert!(pt.code.contains("async fn requires an executor runtime"));
        assert!(
            pt.code
                .contains("unsafe fn requires explicit safety preconditions")
        );

        let kani = generate_kani_harnesses(&manifest, "my_crate", false).expect("kani");
        assert_eq!(kani.generated, 1);
        assert_eq!(kani.skipped, 2);
        assert!(kani.code.contains("async fn requires an executor runtime"));
        assert!(
            kani.code
                .contains("unsafe fn requires explicit safety preconditions")
        );
    }

    #[test]
    fn detects_lib_name_and_handles_workspace_root_without_broken_crate_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"pkg-name\"\nversion = \"0.1.0\"\n[lib]\nname = \"custom-lib-name\"\n",
        )
        .expect("write Cargo.toml");
        assert_eq!(detect_crate_name(dir.path()), "custom_lib_name");

        let ws_single = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(ws_single.path().join("crates/app")).expect("mkdir");
        std::fs::write(
            ws_single.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/app\"]\n",
        )
        .expect("write ws Cargo.toml");
        std::fs::write(
            ws_single.path().join("crates/app/Cargo.toml"),
            "[package]\nname = \"single-app\"\nversion = \"0.1.0\"\n",
        )
        .expect("write member Cargo.toml");
        assert_eq!(detect_crate_name(ws_single.path()), "single_app");

        let ws_multi = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            ws_multi.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/a\", \"crates/b\"]\n",
        )
        .expect("write multi-ws Cargo.toml");
        let resolved = detect_crate_name(ws_multi.path());
        let manifest = ContractManifest::new(
            ws_multi.path().to_string_lossy(),
            vec![sample_free_fn(
                "crates::a::src::lib::f",
                vec![("x", "u16")],
                &[],
                &["ret == x"],
            )],
            0,
            0,
        );
        let err = generate_proptest_suite(&manifest, &resolved, false)
            .err()
            .expect("multi-member workspace root without package should error");
        assert!(err.contains("--crate-name"), "{err}");
    }

    #[test]
    fn guards_external_invariant_when_rattle_contracts_dep_is_absent() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"ext-only\"\nversion = \"0.1.0\"\n[dependencies]\nserde = \"1\"\n",
        )
        .expect("write Cargo.toml");

        let items = vec![
            sample_struct_with_invariant("src::lib::Gauge", "self.val <= 100"),
            sample_item(
                "src::lib::Gauge::new",
                ItemKind::Method,
                vec![("val", "u16")],
                "Self",
                &["val <= 100"],
                &["ret.val() == val"],
            ),
            sample_item(
                "src::lib::Gauge::bump",
                ItemKind::Method,
                vec![("self", "&mut self"), ("delta", "u16")],
                "u16",
                &["delta < 10"],
                &["ret <= 100"],
            ),
        ];
        let manifest = ContractManifest::new(dir.path().to_string_lossy(), items, 0, 0);

        let pt = generate_proptest_suite(&manifest, "ext_only", false).expect("proptest");
        assert_eq!(pt.generated, 2);
        assert!(
            !pt.code
                .contains("prop_assert!(::rattle_contracts::Invariant::check_invariant(&__self))"),
            "{}",
            pt.code
        );
        assert!(pt.code.contains("NOTE: skipped"), "{}", pt.code);

        let kani = generate_kani_harnesses(&manifest, "ext_only", false).expect("kani");
        assert_eq!(kani.generated, 2);
        assert!(
            !kani
                .code
                .contains("kani::assert(::rattle_contracts::Invariant::check_invariant(&__self)"),
            "{}",
            kani.code
        );
    }

    #[test]
    fn skips_external_invariant_when_only_dev_dependencies_exist_without_rattle_contracts() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"dev-only\"\nversion = \"0.1.0\"\n[dev-dependencies]\ncontracts = \"0.6\"\n",
        )
        .expect("write Cargo.toml");

        let items = vec![
            sample_struct_with_invariant("src::lib::Gauge", "self.val <= 100"),
            sample_item(
                "src::lib::Gauge::new",
                ItemKind::Method,
                vec![("val", "u16")],
                "Self",
                &["val <= 100"],
                &["ret.val() == val"],
            ),
            sample_item(
                "src::lib::Gauge::bump",
                ItemKind::Method,
                vec![("self", "&mut self"), ("delta", "u16")],
                "u16",
                &["delta < 10"],
                &["ret <= 100"],
            ),
        ];
        let manifest = ContractManifest::new(dir.path().to_string_lossy(), items, 0, 0);
        assert!(!manifest_allows_rattle_invariant(&manifest, "dev_only"));

        let pt = generate_proptest_suite(&manifest, "dev_only", false).expect("proptest");
        assert!(
            !pt.code
                .contains("prop_assert!(::rattle_contracts::Invariant::check_invariant(&__self))"),
            "{}",
            pt.code
        );
        assert!(pt.code.contains("NOTE: skipped"), "{}", pt.code);
    }

    #[test]
    fn supports_option_self_constructor_with_type_binding_in_proptest_and_kani() {
        let mut ctor = sample_item(
            "src::lib::Ring < T >::with_capacity",
            ItemKind::Method,
            vec![("cap", "usize")],
            "Option<Self>",
            &["cap > 0"],
            &["ret.is_some()"],
        );
        ctor.generics = vec!["T".to_owned()];

        let mut method = sample_item(
            "src::lib::Ring < T >::contains",
            ItemKind::Method,
            vec![("self", "&self"), ("item", "T")],
            "bool",
            &[],
            &["ret || !ret"],
        );
        method.generics = vec!["T".to_owned()];
        method.signature = "pub fn contains(&self, item: T) -> bool".to_owned();

        let manifest = ContractManifest::new(".", vec![ctor, method], 0, 0);
        let mut bindings = BTreeMap::new();
        bindings.insert("T".to_owned(), "u16".to_owned());
        let opts = CodegenOptions {
            arbitrary: false,
            type_bindings: bindings,
            unwind: None,
        };

        let pt = generate_proptest_suite_with_options(&manifest, "ring_crate", false, &opts)
            .expect("proptest");
        assert_eq!(pt.generated, 2);
        assert!(pt.code.contains("ring_crate::Ring::<u16>::with_capacity"));
        assert!(pt.code.contains("Some(v) => v,"));
        assert!(pt.code.contains("None => return Ok(()),"));

        let kani = generate_kani_harnesses_with_options(&manifest, "ring_crate", false, &opts)
            .expect("kani");
        assert_eq!(kani.generated, 2);
        assert!(kani.code.contains("ring_crate::Ring::<u16>::with_capacity"));
        assert!(kani.code.contains("Some(v) => v,"));
        assert!(kani.code.contains("None => return,"));
    }

    #[test]
    fn verus_expr_lowering_rewrites_old_ret_and_implies() {
        let e1 = lower_verus_contract_expr("old(self.count) + 1 == self.count && ret >= 0")
            .expect("lower e1");
        assert!(
            e1.contains("old(self).count") || e1.contains("old (self) . count"),
            "{e1}"
        );
        assert!(e1.contains("result >= 0"), "{e1}");

        let e2 = lower_verus_contract_expr("implies(x > 0, ret > old(x))").expect("lower e2");
        assert!(e2.contains("==>"), "{e2}");
        assert!(
            e2.contains("result > old(x)") || e2.contains("result > old (x)"),
            "{e2}"
        );
    }

    #[test]
    fn verus_codegen_emits_real_body_and_skips_missing_body_without_escapes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("mkdir src");
        std::fs::write(
            src_dir.join("lib.rs"),
            r#"
#[spec_fn]
pub fn is_pos(x: u32) -> bool {
    x > 0
}

pub fn inc(x: u32) -> u32 {
    x + 1
}
"#,
        )
        .expect("write lib.rs");

        let mut ok_item = sample_item(
            "demo::inc",
            ItemKind::Fn,
            vec![("x", "u32")],
            "u32",
            &["x < 100"],
            &["ret > x"],
        );
        ok_item.file = "src/lib.rs".to_owned();

        let mut missing_body_item = sample_item(
            "demo::missing_fn",
            ItemKind::Fn,
            vec![("x", "u32")],
            "u32",
            &["x > 0"],
            &["ret >= x"],
        );
        missing_body_item.file = "src/nonexistent.rs".to_owned();

        let manifest = ContractManifest::new(
            dir.path().to_str().unwrap(),
            vec![ok_item, missing_body_item],
            0,
            0,
        );
        let suite = generate_verus_module(&manifest, "demo", false).expect("verus suite");
        assert_eq!(suite.generated, 1);
        assert_eq!(suite.skipped, 1);
        assert!(suite.code.contains("use vstd::prelude::*;"));
        assert!(suite.code.contains("verus! {"));
        assert!(suite.code.contains("pub open spec fn is_pos"));
        assert!(suite.code.contains("-> (result: u32)"));
        assert!(suite.code.contains("result > x"));
        assert!(!suite.code.contains("external_body"));
        assert!(!suite.code.contains("admit("));
        assert!(!suite.code.contains("assume("));
        assert_eq!(
            suite.harnesses[1].skip_reason.as_deref(),
            Some("body unavailable or unsupported in standalone Verus lowering")
        );
    }
}

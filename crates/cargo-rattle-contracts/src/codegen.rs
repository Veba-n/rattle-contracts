use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use proc_macro2::{Delimiter, Group, Spacing, TokenStream, TokenTree};
use quote::quote;
use rattle_ir::{ContractItem, ContractManifest, ContractStatus, ItemKind, Visibility};
use syn::visit::Visit;
use syn::visit_mut::{self, VisitMut};

use crate::config::{MAX_SOURCE_BYTES, read_to_string_bounded};

const MAX_DEPTH: usize = 64;
const MAX_TYPE_DEPTH: usize = 16;

pub struct GeneratedSuite {
    pub code: String,
    pub generated: usize,
    pub skipped: usize,
}

/// Attempts to infer the package crate identifier from `<root>/Cargo.toml`.
#[must_use]
pub fn detect_crate_name(root: &Path) -> String {
    let manifest_path = root.join("Cargo.toml");
    if let Ok(raw) = read_to_string_bounded(&manifest_path, MAX_SOURCE_BYTES)
        && let Ok(val) = toml::from_str::<toml::Value>(&raw)
        && let Some(name) = val
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(toml::Value::as_str)
    {
        return name.replace('-', "_");
    }
    "crate".to_owned()
}

/// Generates a `proptest` integration test suite from a `ContractManifest`.
pub fn generate_proptest_suite(
    manifest: &ContractManifest,
    crate_name: &str,
    include_private: bool,
) -> Result<GeneratedSuite, String> {
    let crate_ident = sanitize_ident(crate_name);
    let mut body = String::new();
    let mut skipped_notes = Vec::new();
    let mut used_names = BTreeSet::new();
    let mut generated = 0usize;
    let mut skipped = 0usize;

    for item in &manifest.items {
        if !matches!(item.kind, ItemKind::Fn | ItemKind::Method)
            || item.status != ContractStatus::Contracted
        {
            continue;
        }
        if !include_private && item.visibility != Visibility::Pub {
            continue;
        }
        if item.inputs.iter().any(|p| p.is_self) {
            skipped += 1;
            skipped_notes.push(format!(
                "// SKIPPED `{}`: requires `self` receiver",
                item.id
            ));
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

        let mut strategies = Vec::new();
        let mut call_args = Vec::new();
        let mut unsupported_ty: Option<String> = None;
        for p in &item.inputs {
            match map_proptest_strategy(&p.ty, 0) {
                Some((strat, pass_by_ref)) => {
                    let arg_name = sanitize_ident(&p.name);
                    strategies.push(format!("{arg_name} in {strat}"));
                    if pass_by_ref {
                        call_args.push(format!("&{arg_name}"));
                    } else {
                        call_args.push(arg_name);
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

        let call_path = build_call_path(&crate_ident, item);
        let test_name = unique_name(
            &format!("prop_{}", sanitize_ident(&item.id)),
            &mut used_names,
        );

        let mut old_bindings = Vec::new();
        let mut seen_old = Vec::new();
        let mut lowered_reqs = Vec::new();
        let mut lowered_enss = Vec::new();
        let mut lower_err = None;

        for req in &item.requires {
            match lower_contract_expr(req, false, false, &mut old_bindings, &mut seen_old) {
                Ok(s) => lowered_reqs.push(s),
                Err(e) => {
                    lower_err = Some(e);
                    break;
                }
            }
        }
        if lower_err.is_none() {
            for ens in &item.ensures {
                match lower_contract_expr(ens, true, false, &mut old_bindings, &mut seen_old) {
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
    let _ = writeln!(out, "// Generated: {generated}, Skipped: {skipped}");
    for note in &skipped_notes {
        let _ = writeln!(out, "{note}");
    }
    let _ = writeln!(out);
    if generated > 0 {
        let _ = writeln!(out, "use proptest::prelude::*;");
        let _ = writeln!(out);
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
    })
}

/// Generates `#[cfg(kani)]` proof harnesses (plus `#[kani::requires]` / `#[kani::ensures]` lowering comments).
pub fn generate_kani_harnesses(
    manifest: &ContractManifest,
    crate_name: &str,
    include_private: bool,
) -> Result<GeneratedSuite, String> {
    let crate_ident = sanitize_ident(crate_name);
    let mut body = String::new();
    let mut skipped_notes = Vec::new();
    let mut used_names = BTreeSet::new();
    let mut generated = 0usize;
    let mut skipped = 0usize;

    for item in &manifest.items {
        if !matches!(item.kind, ItemKind::Fn | ItemKind::Method)
            || item.status != ContractStatus::Contracted
        {
            continue;
        }
        if !include_private && item.visibility != Visibility::Pub {
            continue;
        }
        if item.inputs.iter().any(|p| p.is_self) {
            skipped += 1;
            skipped_notes.push(format!(
                "// SKIPPED `{}`: requires `self` receiver",
                item.id
            ));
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

        let mut decls = Vec::new();
        let mut call_args = Vec::new();
        let mut unsupported_ty: Option<String> = None;
        for p in &item.inputs {
            match map_kani_param(&p.name, &p.ty) {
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
        if let Some(reason) = unsupported_ty {
            skipped += 1;
            skipped_notes.push(format!(
                "// SKIPPED `{}`: unsupported Kani symbolic type ({reason})",
                item.id
            ));
            continue;
        }

        let call_path = build_call_path(&crate_ident, item);
        let harness_name = unique_name(
            &format!("verify_{}", sanitize_ident(&item.id)),
            &mut used_names,
        );

        let mut old_bindings = Vec::new();
        let mut seen_old = Vec::new();
        let mut kani_reqs = Vec::new();
        let mut kani_enss = Vec::new();
        let mut contract_attr_enss = Vec::new();
        let mut lower_err = None;

        for req in &item.requires {
            match lower_contract_expr(req, false, false, &mut old_bindings, &mut seen_old) {
                Ok(s) => kani_reqs.push(s),
                Err(e) => {
                    lower_err = Some(e);
                    break;
                }
            }
        }
        if lower_err.is_none() {
            for ens in &item.ensures {
                match lower_contract_expr(ens, true, false, &mut old_bindings, &mut seen_old) {
                    Ok(s) => kani_enss.push(s),
                    Err(e) => {
                        lower_err = Some(e);
                        break;
                    }
                }
                let mut attr_old = Vec::new();
                let mut attr_seen = Vec::new();
                if let Ok(s) = lower_contract_expr(ens, true, true, &mut attr_old, &mut attr_seen) {
                    contract_attr_enss.push(s);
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
        let _ = writeln!(body, "    // Kani contract equivalent for `{}`:", item.id);
        for req in &kani_reqs {
            let _ = writeln!(body, "    // #[kani::requires({req})]");
        }
        for ens in &contract_attr_enss {
            let _ = writeln!(body, "    // #[kani::ensures(|result| {ens})]");
        }
        let _ = writeln!(body, "    #[kani::proof]");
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
    })
}

fn build_call_path(crate_ident: &str, item: &ContractItem) -> String {
    let mut parts: Vec<&str> = item.id.split("::").collect();
    // Strip leading `src::lib`, `src::main`, `src`, or `examples::<pkg>::src::lib|main`.
    if let Some(pos) = parts.iter().position(|p| *p == "src") {
        let mut drop_end = pos + 1;
        if matches!(parts.get(drop_end), Some(&"lib" | &"main")) {
            drop_end += 1;
        }
        parts = parts[drop_end..].to_vec();
    }
    if parts.is_empty() {
        crate_ident.to_owned()
    } else {
        format!("{crate_ident}::{}", parts.join("::"))
    }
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

fn map_proptest_strategy(ty: &str, depth: usize) -> Option<(String, bool)> {
    if depth > MAX_TYPE_DEPTH {
        return None;
    }
    let compact: String = ty.chars().filter(|c| !c.is_whitespace()).collect();
    if is_scalar_type(&compact) {
        return Some((format!("proptest::arbitrary::any::<{compact}>()"), false));
    }
    match compact.as_str() {
        "String" => return Some(("\".{0,32}\"".to_owned(), false)),
        "&str" => return Some(("\".{0,32}\"".to_owned(), true)),
        _ => {}
    }
    if let Some(inner) = compact
        .strip_prefix("Vec<")
        .and_then(|s| s.strip_suffix('>'))
    {
        let (strat, _) = map_proptest_strategy(inner, depth + 1)?;
        return Some((format!("proptest::collection::vec({strat}, 0..16)"), false));
    }
    if let Some(inner) = compact.strip_prefix("&[").and_then(|s| s.strip_suffix(']')) {
        let (strat, _) = map_proptest_strategy(inner, depth + 1)?;
        return Some((format!("proptest::collection::vec({strat}, 0..16)"), true));
    }
    if let Some(inner) = compact
        .strip_prefix("Option<")
        .and_then(|s| s.strip_suffix('>'))
    {
        let (strat, _) = map_proptest_strategy(inner, depth + 1)?;
        return Some((format!("proptest::option::of({strat})"), false));
    }
    None
}

fn map_kani_param(name: &str, ty: &str) -> Option<(Vec<String>, String)> {
    let ident = sanitize_ident(name);
    let compact: String = ty.chars().filter(|c| !c.is_whitespace()).collect();
    if is_scalar_type(&compact) {
        return Some((
            vec![format!("let {ident}: {compact} = kani::any();")],
            ident,
        ));
    }
    if let Some(inner) = compact.strip_prefix("&[").and_then(|s| s.strip_suffix(']'))
        && is_scalar_type(inner)
    {
        let buf = format!("__buf_{ident}");
        let len = format!("__len_{ident}");
        return Some((
            vec![
                format!("let {buf}: [{inner}; 8] = kani::any();"),
                format!("let {len}: usize = kani::any();"),
                format!("kani::assume({len} <= 8);"),
                format!("let {ident}: &[{inner}] = &{buf}[..{len}];"),
            ],
            ident,
        ));
    }
    if let Some((inner, len_str)) = compact
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.split_once(';'))
        && is_scalar_type(inner)
        && len_str.parse::<usize>().is_ok_and(|n| n <= 32)
    {
        return Some((
            vec![format!("let {ident}: [{inner}; {len_str}] = kani::any();")],
            ident,
        ));
    }
    None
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
    old_bindings: &mut Vec<(String, String)>,
    seen_old: &mut Vec<(String, String)>,
) -> Result<String, String> {
    let ts: TokenStream = raw
        .parse()
        .map_err(|e| format!("failed tokenizing `{raw}`: {e}"))?;
    let rewritten = rewrite_implication_bounded(ts, 0)?;
    let mut expr: syn::Expr =
        syn::parse2(rewritten).map_err(|e| format!("failed parsing `{raw}`: {e}"))?;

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
    if depth > MAX_DEPTH {
        return Err("expression nesting exceeds maximum depth (64)".to_owned());
    }
    let tts: Vec<TokenTree> = tokens.into_iter().collect();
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
            let lhs = rewrite_implication_bounded(lhs_raw, depth + 1)?;
            let rhs = rewrite_implication_bounded(rhs_raw, depth + 1)?;
            return Ok(quote! { (!(#lhs) || (#rhs)) });
        }
    }
    let mut out = TokenStream::new();
    for tt in tts {
        match tt {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis => {
                let inner = rewrite_implication_bounded(g.stream(), depth + 1)?;
                let mut rebuilt = Group::new(Delimiter::Parenthesis, inner);
                rebuilt.set_span(g.span());
                out.extend(std::iter::once(TokenTree::Group(rebuilt)));
            }
            other => out.extend(std::iter::once(other)),
        }
    }
    Ok(out)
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

#[cfg(test)]
mod tests {
    use super::*;
    use rattle_ir::ParamSpec;

    fn sample_free_fn(
        id: &str,
        inputs: Vec<(&str, &str)>,
        requires: &[&str],
        ensures: &[&str],
    ) -> ContractItem {
        ContractItem {
            id: id.to_owned(),
            kind: ItemKind::Fn,
            visibility: Visibility::Pub,
            file: "src/lib.rs".to_owned(),
            line: 1,
            signature: format!("pub fn {id}()"),
            status: ContractStatus::Contracted,
            opaque: false,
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
            output_ty: "u16".to_owned(),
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
        assert!(kani.code.contains("#[kani::proof]"));
        assert!(kani.code.contains("kani::assume(raw <= 4095)"));
        assert!(
            kani.code
                .contains("#[kani::ensures(|result| result <= 3300)]")
        );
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
            &mut olds,
            &mut seen,
        )
        .expect("lower");
        assert_eq!(olds.len(), 1);
        assert!(out.contains("result . foo"));
        assert!(out.contains("__rattle_old_0"));

        let deep = format!("{}true{}", "(".repeat(80), ")".repeat(80));
        let err = lower_contract_expr(&deep, false, false, &mut olds, &mut seen).unwrap_err();
        assert!(err.contains("maximum depth"));
    }
}

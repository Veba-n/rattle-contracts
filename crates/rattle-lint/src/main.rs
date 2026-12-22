#![feature(rustc_private)]

extern crate rustc_attr_ir;
extern crate rustc_driver;
extern crate rustc_hir;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_span;

use std::collections::BTreeSet;
use std::process::ExitCode;

use rustc_attr_ir::Attribute;
use rustc_driver::{Callbacks, Compilation, catch_with_exit_code, compiler_entrypoint};
use rustc_hir::{
    BodyId, Expr, ExprKind, ImplItemKind, ItemKind, StmtKind, def_id::LocalDefId,
};
use rustc_interface::interface::Compiler;
use rustc_middle::ty::TyCtxt;

/// Interior mutability types disallowed inside `#[spec_fn]` bodies/signatures.
const IMPURE_TYPE_FRAGMENTS: &[&str] = &[
    "core::cell::Cell",
    "core::cell::RefCell",
    "core::cell::UnsafeCell",
    "std::sync::Mutex",
    "std::sync::poison::Mutex",
    "std::sync::poison::mutex::Mutex",
    "std::sync::nonpoison::Mutex",
    "std::sync::RwLock",
    "std::sync::poison::RwLock",
    "std::sync::poison::rwlock::RwLock",
    "std::sync::nonpoison::RwLock",
    "core::sync::atomic::Atomic",
];

#[derive(Default)]
struct DetectedMarkers {
    has_contract: bool,
    is_spec_fn: bool,
    has_exempt: bool,
}

fn scan_expr_markers<'tcx>(
    tcx: TyCtxt<'tcx>,
    expr: &'tcx Expr<'tcx>,
    out: &mut DetectedMarkers,
) {
    match expr.kind {
        ExprKind::Block(block, _) => {
            for stmt in block.stmts {
                if let StmtKind::Item(item_id) = stmt.kind {
                    if matches!(tcx.hir_item(item_id).kind, ItemKind::Const(..)) {
                        match tcx.item_name(item_id.owner_id.to_def_id()).as_str() {
                            "__RATTLE_MARKER_CONTRACT" => out.has_contract = true,
                            "__RATTLE_MARKER_SPEC_FN" => out.is_spec_fn = true,
                            "__RATTLE_MARKER_EXEMPT" => out.has_exempt = true,
                            _ => {}
                        }
                    }
                }
            }
            if let Some(tail) = block.expr {
                scan_expr_markers(tcx, tail, out);
            }
        }
        ExprKind::Closure(closure) => {
            scan_expr_markers(tcx, tcx.hir_body(closure.body).value, out);
        }
        _ => {}
    }
}

fn detect_rattle_markers(tcx: TyCtxt<'_>, body_id: BodyId) -> DetectedMarkers {
    let mut markers = DetectedMarkers::default();
    scan_expr_markers(tcx, tcx.hir_body(body_id).value, &mut markers);
    markers
}

#[allow(dead_code)]
fn has_rattle_marker(tcx: TyCtxt<'_>, body_id: BodyId) -> bool {
    let markers = detect_rattle_markers(tcx, body_id);
    markers.has_contract || markers.is_spec_fn || markers.has_exempt
}

struct RattleLintCallbacks {
    findings: usize,
}

impl Callbacks for RattleLintCallbacks {
    fn after_analysis(&mut self, _compiler: &Compiler, tcx: TyCtxt<'_>) -> Compilation {
        self.findings += check_crate_hir(tcx);
        Compilation::Continue
    }
}

fn should_skip_crate(tcx: TyCtxt<'_>) -> bool {
    let Ok(list) = std::env::var("RATTLE_LINT_SKIP_CRATES") else {
        return false;
    };
    let crate_name = tcx.crate_name(rustc_hir::def_id::LOCAL_CRATE);
    let name = crate_name.as_str();
    list.split(',').map(str::trim).any(|s| s == name)
}

fn check_crate_hir(tcx: TyCtxt<'_>) -> usize {
    if should_skip_crate(tcx) {
        return 0;
    }
    let mut findings = 0;
    for id in tcx.hir_free_items() {
        let item = tcx.hir_item(id);
        match item.kind {
            ItemKind::Fn {
                ident,
                body,
                has_body,
                ..
            } => {
                findings += inspect_fn(
                    tcx,
                    id.owner_id.def_id,
                    ident.name.as_str(),
                    has_body.then_some(body),
                    false,
                );
            }
            ItemKind::Impl(imp) => {
                let is_trait_impl = imp.of_trait.is_some();
                for item_id in imp.items {
                    let impl_item = tcx.hir_impl_item(*item_id);
                    if let ImplItemKind::Fn(_, body_id) = impl_item.kind {
                        findings += inspect_fn(
                            tcx,
                            item_id.owner_id.def_id,
                            impl_item.ident.name.as_str(),
                            Some(body_id),
                            is_trait_impl,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    findings
}

fn is_impure_type_rendered(rendered: &str) -> bool {
    IMPURE_TYPE_FRAGMENTS
        .iter()
        .any(|frag| rendered.contains(frag))
}

fn inspect_fn(
    tcx: TyCtxt<'_>,
    def_id: LocalDefId,
    name: &str,
    body_id: Option<BodyId>,
    is_trait_impl: bool,
) -> usize {
    let markers = body_id
        .map(|id| detect_rattle_markers(tcx, id))
        .unwrap_or_default();
    let attrs = tcx.hir_attrs(tcx.local_def_id_to_hir_id(def_id));
    let mut is_spec_fn = markers.is_spec_fn;
    let mut has_contract = markers.has_contract;
    let mut has_exempt = markers.has_exempt;
    for attr in attrs {
        let (Attribute::Tool { item: attr_item, .. } | Attribute::DeriveHelper(attr_item)) = attr
        else {
            continue;
        };
        let sym_str = attr_item
            .path
            .segments
            .iter()
            .map(|seg| seg.as_str())
            .collect::<Vec<_>>()
            .join("::");
        if sym_str.ends_with("spec_fn") {
            is_spec_fn = true;
        } else if sym_str.ends_with("requires")
            || sym_str.ends_with("ensures")
            || sym_str.ends_with("contract")
        {
            has_contract = true;
        } else if sym_str.ends_with("exempt") {
            has_exempt = true;
        }
    }

    let mut findings = 0;
    if is_spec_fn {
        let mut reported = BTreeSet::new();
        let sig = tcx.fn_sig(def_id.to_def_id()).skip_binder();
        for input_ty in sig.inputs().skip_binder() {
            let rendered = format!("{input_ty:?}");
            if is_impure_type_rendered(&rendered) && reported.insert(("accepts", rendered.clone()))
            {
                eprintln!(
                    "rattle-lint[impure_spec_fn]: `{name}` accepts interior-mutability type `{rendered}`"
                );
                findings += 1;
            }
        }
        let output_ty = sig.output().skip_binder();
        let rendered_out = format!("{output_ty:?}");
        if is_impure_type_rendered(&rendered_out)
            && reported.insert(("returns", rendered_out.clone()))
        {
            eprintln!(
                "rattle-lint[impure_spec_fn]: `{name}` returns interior-mutability type `{rendered_out}`"
            );
            findings += 1;
        }
        if tcx.has_typeck_results(def_id) {
            for (_, &expr_ty) in tcx.typeck(def_id).node_types().items_in_stable_order() {
                let rendered = format!("{expr_ty:?}");
                if is_impure_type_rendered(&rendered) && reported.insert(("uses", rendered.clone()))
                {
                    eprintln!(
                        "rattle-lint[impure_spec_fn]: `{name}` uses interior-mutability type `{rendered}` in body"
                    );
                    findings += 1;
                }
            }
        }
    } else if !is_trait_impl
        && tcx.visibility(def_id.to_def_id()).is_public()
        && !has_contract
        && !has_exempt
    {
        eprintln!(
            "rattle-lint[missing_contract_hir]: public item `{name}` lacks contract or `#[exempt]` (macro-expanded check)"
        );
        findings += 1;
    }
    findings
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().collect();
    // When invoked as `RUSTC_WORKSPACE_WRAPPER`, argv[1] is the path to `rustc`.
    let args = if raw_args.len() > 1 && raw_args[1].ends_with("rustc") {
        let mut shifted = vec![raw_args[0].clone()];
        shifted.extend_from_slice(&raw_args[2..]);
        shifted
    } else {
        raw_args
    };
    let deny = matches!(
        std::env::var("RATTLE_LINT_DENY").as_deref(),
        Ok("1" | "true")
    );
    let mut callbacks = RattleLintCallbacks { findings: 0 };
    let exit = catch_with_exit_code(|| compiler_entrypoint(&args, &mut callbacks));
    if deny && callbacks.findings > 0 {
        eprintln!(
            "rattle-lint: {} finding(s) rejected because RATTLE_LINT_DENY is enabled",
            callbacks.findings
        );
        return ExitCode::FAILURE;
    }
    exit
}

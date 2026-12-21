#![feature(rustc_private)]

extern crate rustc_attr_ir;
extern crate rustc_driver;
extern crate rustc_hir;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_span;

use std::process::ExitCode;

use rustc_attr_ir::Attribute;
use rustc_driver::{Callbacks, Compilation, catch_with_exit_code, compiler_entrypoint};
use rustc_hir::{ImplItemKind, ItemKind, def_id::LocalDefId};
use rustc_interface::interface::Compiler;
use rustc_middle::ty::TyCtxt;

/// Interior mutability types disallowed inside `#[spec_fn]` bodies/signatures.
const IMPURE_TYPE_FRAGMENTS: &[&str] = &[
    "core::cell::Cell",
    "core::cell::RefCell",
    "core::cell::UnsafeCell",
    "std::sync::Mutex",
    "std::sync::RwLock",
    "core::sync::atomic::Atomic",
];

struct RattleLintCallbacks;

impl Callbacks for RattleLintCallbacks {
    fn after_analysis(&mut self, _compiler: &Compiler, tcx: TyCtxt<'_>) -> Compilation {
        check_crate_hir(tcx);
        Compilation::Continue
    }
}

fn check_crate_hir(tcx: TyCtxt<'_>) {
    for id in tcx.hir_free_items() {
        let item = tcx.hir_item(id);
        match item.kind {
            ItemKind::Fn { ident, .. } => {
                inspect_fn(tcx, id.owner_id.def_id, ident.name.as_str());
            }
            ItemKind::Impl(imp) => {
                for item_id in imp.items {
                    let impl_item = tcx.hir_impl_item(*item_id);
                    if matches!(impl_item.kind, ImplItemKind::Fn(..)) {
                        inspect_fn(tcx, item_id.owner_id.def_id, impl_item.ident.name.as_str());
                    }
                }
            }
            _ => {}
        }
    }
}

fn inspect_fn(tcx: TyCtxt<'_>, def_id: LocalDefId, name: &str) {
    let attrs = tcx.hir_attrs(tcx.local_def_id_to_hir_id(def_id));
    let mut is_spec_fn = false;
    let mut has_contract = false;
    let mut has_exempt = false;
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

    if is_spec_fn {
        let sig = tcx.fn_sig(def_id.to_def_id()).skip_binder();
        for input_ty in sig.inputs().skip_binder() {
            let rendered = format!("{input_ty:?}");
            if IMPURE_TYPE_FRAGMENTS.iter().any(|frag| rendered.contains(frag)) {
                eprintln!(
                    "rattle-lint[impure_spec_fn]: `{name}` accepts interior-mutability type `{rendered}`"
                );
            }
        }
    } else if tcx.visibility(def_id.to_def_id()).is_public() && !has_contract && !has_exempt {
        eprintln!(
            "rattle-lint[missing_contract_hir]: public item `{name}` lacks contract or `#[exempt]` (macro-expanded check)"
        );
    }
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
    let mut callbacks = RattleLintCallbacks;
    catch_with_exit_code(|| compiler_entrypoint(&args, &mut callbacks))
}

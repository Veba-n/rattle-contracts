use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::visit_mut::{self, VisitMut};
use syn::{Attribute, Block, Expr, FnArg, ImplItem, Item, ItemFn, ReturnType, Stmt, Type};

use crate::parse::{
    find_bare_ident, parse_clause, parse_contract_args, parse_exempt_args, Clause, OldExtractor,
    ParsedContracts,
};

fn rattle_attr_name(attr: &Attribute) -> Option<String> {
    let segs = &attr.path().segments;
    if segs.is_empty() {
        return None;
    }
    if segs.len() == 1 {
        return Some(segs[0].ident.to_string());
    }
    if segs.len() == 2 {
        let prefix = segs[0].ident.to_string();
        if prefix == "rattle_contracts" || prefix == "rattle_macros" {
            return Some(segs[1].ident.to_string());
        }
    }
    if segs.len() == 3 && segs[0].ident == "rattle_contracts" && segs[1].ident == "prelude" {
        return Some(segs[2].ident.to_string());
    }
    None
}

fn coalesce_fn_attrs(attrs: &mut Vec<Attribute>, acc: &mut ParsedContracts) -> syn::Result<bool> {
    let mut keep = Vec::with_capacity(attrs.len());
    let mut has_exempt = false;
    for attr in attrs.drain(..) {
        match rattle_attr_name(&attr).as_deref() {
            Some("requires") => {
                let ts = attr.meta.require_list()?.tokens.clone();
                acc.requires.push(parse_clause(ts, false)?);
            }
            Some("ensures") => {
                let ts = attr.meta.require_list()?.tokens.clone();
                acc.ensures.push(parse_clause(ts, true)?);
            }
            Some("invariant") => {
                let ts = attr.meta.require_list()?.tokens.clone();
                acc.invariants.push(parse_clause(ts, false)?);
            }
            Some("contract") => {
                let ts = attr.meta.require_list()?.tokens.clone();
                let inner = parse_contract_args(ts)?;
                acc.requires.extend(inner.requires);
                acc.ensures.extend(inner.ensures);
                acc.invariants.extend(inner.invariants);
                acc.specs.extend(inner.specs);
            }
            Some("exempt") => {
                has_exempt = true;
                keep.push(attr);
            }
            _ => keep.push(attr),
        }
    }
    *attrs = keep;
    Ok(has_exempt)
}

fn emit_check(kind_ident: &str, fn_name: &str, clause: &Clause) -> TokenStream {
    let kind = syn::Ident::new(kind_ident, clause.span);
    let expr = &clause.expr;
    let rendered = &clause.rendered;
    let msg_tokens = match &clause.message {
        Some(m) => quote!(::core::option::Option::Some(#m)),
        None => quote!(::core::option::Option::None),
    };
    quote_spanned! {clause.span=>
        #[allow(
            clippy::nonminimal_bool,
            clippy::overly_complex_bool_expr,
            clippy::neg_cmp_op_on_partial_ord,
            clippy::bool_comparison,
            unused_parens
        )]
        if !(#expr) {
            ::rattle_contracts::__core::handle_violation(
                ::rattle_contracts::__core::ContractViolation {
                    kind: ::rattle_contracts::__core::ClauseKind::#kind,
                    function: #fn_name,
                    file: ::core::file!(),
                    line: ::core::line!(),
                    column: ::core::column!(),
                    expression: #rendered,
                    message: #msg_tokens,
                },
            );
        }
    }
}

fn emit_type_invariant_check(
    kind_label: &str,
    fn_name: &str,
    target: TokenStream,
    span: Span,
) -> TokenStream {
    let msg = format!("type invariant failed ({kind_label})");
    quote_spanned! {span=>
        if !::rattle_contracts::__core::Invariant::check_invariant(#target) {
            ::rattle_contracts::__core::handle_violation(
                ::rattle_contracts::__core::ContractViolation {
                    kind: ::rattle_contracts::__core::ClauseKind::Invariant,
                    function: #fn_name,
                    file: ::core::file!(),
                    line: ::core::line!(),
                    column: ::core::column!(),
                    expression: "self.check_invariant()",
                    message: ::core::option::Option::Some(#msg),
                },
            );
        }
    }
}

fn emit_kani_check(kind_ident: &str, clause: &Clause) -> TokenStream {
    let expr = &clause.expr;
    if kind_ident == "Requires" {
        return quote_spanned! {clause.span=>
            #[allow(
                clippy::nonminimal_bool,
                clippy::overly_complex_bool_expr,
                clippy::neg_cmp_op_on_partial_ord,
                clippy::bool_comparison,
                unused_parens
            )]
            kani::assume(#expr);
        };
    }
    let assert_msg = match &clause.message {
        Some(m) => quote!(#m),
        None => {
            let label = match kind_ident {
                "Ensures" => "ensures",
                "Invariant" => "invariant",
                "LoopInvariant" => "loop_invariant",
                _ => "contract",
            };
            let fallback = format!("rattle {label} failed: {}", clause.rendered);
            quote!(#fallback)
        }
    };
    quote_spanned! {clause.span=>
        #[allow(
            clippy::nonminimal_bool,
            clippy::overly_complex_bool_expr,
            clippy::neg_cmp_op_on_partial_ord,
            clippy::bool_comparison,
            unused_parens
        )]
        kani::assert(#expr, #assert_msg);
    }
}

fn emit_kani_type_invariant_check(
    kind_label: &str,
    target: TokenStream,
    span: Span,
) -> TokenStream {
    let msg = format!("rattle invariant failed: type invariant ({kind_label})");
    quote_spanned! {span=>
        kani::assert(
            ::rattle_contracts::__core::Invariant::check_invariant(#target),
            #msg,
        );
    }
}

#[derive(Clone, Copy)]
enum SelfReceiver {
    None,
    Ref,
    MutRef,
    Owned,
}

fn detect_self_receiver(sig: &syn::Signature) -> SelfReceiver {
    match sig.inputs.first() {
        Some(FnArg::Receiver(r)) => {
            if r.reference.is_some() {
                if r.mutability.is_some() {
                    SelfReceiver::MutRef
                } else {
                    SelfReceiver::Ref
                }
            } else {
                SelfReceiver::Owned
            }
        }
        _ => SelfReceiver::None,
    }
}

fn has_param_named(sig: &syn::Signature, name: &str) -> bool {
    sig.inputs.iter().any(|arg| match arg {
        FnArg::Typed(pt) => matches!(&*pt.pat, syn::Pat::Ident(pi) if pi.ident == name),
        FnArg::Receiver(_) => false,
    })
}

fn returns_impl_trait(ret_ty: &Type) -> bool {
    let mut finder = ImplTraitFinder(false);
    finder.visit_type(ret_ty);
    finder.0
}

struct ImplTraitFinder(bool);
impl Visit<'_> for ImplTraitFinder {
    fn visit_type_impl_trait(&mut self, _: &syn::TypeImplTrait) {
        self.0 = true;
    }
}

/// Replaces elided reference lifetimes (`&T` / `&mut T`) with `'_` so closure
/// return annotations compile in Rust 2021 while preserving coercion context.
fn fill_elided_lifetimes(ty: &Type) -> Type {
    struct ElidedLifetimeFiller;
    impl VisitMut for ElidedLifetimeFiller {
        fn visit_type_reference_mut(&mut self, node: &mut syn::TypeReference) {
            if node.lifetime.is_none() {
                node.lifetime = Some(syn::Lifetime::new("'_", node.and_token.span()));
            }
            visit_mut::visit_type_reference_mut(self, node);
        }
        fn visit_type_bare_fn_mut(&mut self, _node: &mut syn::TypeBareFn) {}
        fn visit_parenthesized_generic_arguments_mut(
            &mut self,
            _node: &mut syn::ParenthesizedGenericArguments,
        ) {
        }
    }
    let mut cloned = ty.clone();
    ElidedLifetimeFiller.visit_type_mut(&mut cloned);
    cloned
}

fn returns_self_kind(output: &ReturnType) -> ReturnSelfKind {
    let ReturnType::Type(_, ty) = output else {
        return ReturnSelfKind::None;
    };
    if is_self_type(ty) {
        return ReturnSelfKind::Direct;
    }
    if let Type::Path(tp) = &**ty {
        if let Some(last) = tp.path.segments.last() {
            let kind = if last.ident == "Option" {
                ReturnSelfKind::Option
            } else if last.ident == "Result" {
                ReturnSelfKind::Result
            } else {
                return ReturnSelfKind::None;
            };
            if let syn::PathArguments::AngleBracketed(ab) = &last.arguments {
                if let Some(syn::GenericArgument::Type(inner)) = ab.args.first() {
                    if is_self_type(inner) {
                        return kind;
                    }
                }
            }
        }
    }
    ReturnSelfKind::None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReturnSelfKind {
    None,
    Direct,
    Option,
    Result,
}

fn is_self_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(tp) if tp.qself.is_none() && tp.path.is_ident("Self"))
}

fn block_has_marker(block: &Block, marker_name: &str) -> bool {
    block.stmts.iter().any(|stmt| match stmt {
        Stmt::Item(Item::Const(c)) => c.ident == marker_name,
        _ => false,
    })
}

/// Injects a zero-cost, doc-hidden `const` HIR marker at the start of a function block.
pub(crate) fn inject_hir_marker(block: &mut Block, marker_name: &str) {
    if block_has_marker(block, marker_name) {
        return;
    }
    let ident = syn::Ident::new(marker_name, Span::call_site());
    let stmt: Stmt = syn::parse_quote! {
        #[doc(hidden)]
        #[allow(dead_code, clippy::items_after_statements)]
        const #ident: () = ();
    };
    block.stmts.insert(0, stmt);
}

/// Lowers a function annotated with `#[contract]`, `#[requires]`, `#[ensures]`, or `#[invariant]`.
pub fn lower_fn(item_fn: ItemFn, initial: ParsedContracts) -> syn::Result<TokenStream> {
    lower_fn_with_type_invariant(item_fn, initial, false)
}

fn lower_fn_with_type_invariant(
    mut item_fn: ItemFn,
    mut contracts: ParsedContracts,
    check_type_invariant: bool,
) -> syn::Result<TokenStream> {
    if let Some(constness) = item_fn.sig.constness {
        return Err(syn::Error::new_spanned(
            constness,
            "rattle runtime contracts are unsupported on `const fn`; use `#[exempt(reason = \"const fn; runtime check unsupported in const context\")]`",
        ));
    }

    let _has_exempt = coalesce_fn_attrs(&mut item_fn.attrs, &mut contracts)?;
    let fn_name = item_fn.sig.ident.to_string();

    if !contracts.ensures.is_empty() && has_param_named(&item_fn.sig, "ret") {
        return Err(syn::Error::new_spanned(
            &item_fn.sig.inputs,
            "parameter named `ret` conflicts with `#[ensures]` return binding `ret`; rename the parameter",
        ));
    }

    let is_unit_return = match &item_fn.sig.output {
        ReturnType::Default => true,
        ReturnType::Type(_, ty) => matches!(&**ty, Type::Tuple(t) if t.elems.is_empty()),
    };
    if is_unit_return {
        for clause in &contracts.ensures {
            if let Some(span) = find_bare_ident(&clause.expr, "ret") {
                return Err(syn::Error::new(
                    span,
                    "`ret` cannot be used in `#[ensures]` on a unit `()` function",
                ));
            }
        }
    }

    let self_recv = detect_self_receiver(&item_fn.sig);
    if matches!(self_recv, SelfReceiver::None) {
        for inv in &contracts.invariants {
            if let Some(span) = find_bare_ident(&inv.expr, "self") {
                return Err(syn::Error::new(
                    span,
                    "`#[invariant]` references `self`, which does not exist on a function without a `self` receiver",
                ));
            }
        }
    }

    // Rewrite `#[loop_invariant(...)]` attributes on loops inside the body.
    let mut loop_rewriter = LoopInvariantRewriter::new(fn_name.clone());
    loop_rewriter.visit_block_mut(&mut item_fn.block);
    if let Some(err) = loop_rewriter.err {
        return Err(err);
    }

    // Preserve pre-OldExtractor `ensures` clauses for formal tool bridges (Creusot, Flux, Mode B Kani).
    let pre_old_ensures: Vec<Clause> = contracts.ensures.clone();
    let _ = &pre_old_ensures;

    // Extract `old(...)` snapshot bindings across all `ensures` clauses.
    let mut core_ensures_candidates: Vec<Expr> = Vec::new();
    let mut old_extractor = OldExtractor::new();
    for clause in &mut contracts.ensures {
        let before = old_extractor.bindings.len();
        old_extractor.visit_expr_mut(&mut clause.expr);
        if let Some(err) = old_extractor.err.take() {
            return Err(err);
        }
        if cfg!(feature = "core-contracts") && old_extractor.bindings.len() == before {
            core_ensures_candidates.push(clause.expr.clone());
        }
    }

    let ret_self = returns_self_kind(&item_fn.sig.output);

    let mut entry_checks = Vec::new();
    let mut exit_checks = Vec::new();
    let mut kani_entry_checks = Vec::new();
    let mut kani_exit_checks = Vec::new();

    if check_type_invariant {
        match self_recv {
            SelfReceiver::Ref | SelfReceiver::MutRef => {
                entry_checks.push(emit_type_invariant_check(
                    "entry",
                    &fn_name,
                    quote!(self),
                    item_fn.sig.span(),
                ));
                exit_checks.push(emit_type_invariant_check(
                    "exit",
                    &fn_name,
                    quote!(self),
                    item_fn.sig.span(),
                ));
                if cfg!(feature = "kani") {
                    kani_entry_checks.push(emit_kani_type_invariant_check(
                        "entry",
                        quote!(self),
                        item_fn.sig.span(),
                    ));
                    kani_exit_checks.push(emit_kani_type_invariant_check(
                        "exit",
                        quote!(self),
                        item_fn.sig.span(),
                    ));
                }
            }
            SelfReceiver::Owned => {
                entry_checks.push(emit_type_invariant_check(
                    "entry",
                    &fn_name,
                    quote!(&self),
                    item_fn.sig.span(),
                ));
                if cfg!(feature = "kani") {
                    kani_entry_checks.push(emit_kani_type_invariant_check(
                        "entry",
                        quote!(&self),
                        item_fn.sig.span(),
                    ));
                }
            }
            SelfReceiver::None => {}
        }
        match ret_self {
            ReturnSelfKind::Direct => {
                let check = emit_type_invariant_check(
                    "constructor exit",
                    &fn_name,
                    quote!(&ret),
                    item_fn.sig.span(),
                );
                exit_checks.push(check);
                if cfg!(feature = "kani") {
                    kani_exit_checks.push(emit_kani_type_invariant_check(
                        "constructor exit",
                        quote!(&ret),
                        item_fn.sig.span(),
                    ));
                }
            }
            ReturnSelfKind::Option => {
                let check = emit_type_invariant_check(
                    "constructor exit",
                    &fn_name,
                    quote!(__rattle_ok),
                    item_fn.sig.span(),
                );
                exit_checks.push(quote! {
                    if let ::core::option::Option::Some(ref __rattle_ok) = ret {
                        #check
                    }
                });
                if cfg!(feature = "kani") {
                    let kani_check = emit_kani_type_invariant_check(
                        "constructor exit",
                        quote!(__rattle_ok),
                        item_fn.sig.span(),
                    );
                    kani_exit_checks.push(quote! {
                        if let ::core::option::Option::Some(ref __rattle_ok) = ret {
                            #kani_check
                        }
                    });
                }
            }
            ReturnSelfKind::Result => {
                let check = emit_type_invariant_check(
                    "constructor exit",
                    &fn_name,
                    quote!(__rattle_ok),
                    item_fn.sig.span(),
                );
                exit_checks.push(quote! {
                    if let ::core::result::Result::Ok(ref __rattle_ok) = ret {
                        #check
                    }
                });
                if cfg!(feature = "kani") {
                    let kani_check = emit_kani_type_invariant_check(
                        "constructor exit",
                        quote!(__rattle_ok),
                        item_fn.sig.span(),
                    );
                    kani_exit_checks.push(quote! {
                        if let ::core::result::Result::Ok(ref __rattle_ok) = ret {
                            #kani_check
                        }
                    });
                }
            }
            ReturnSelfKind::None => {}
        }
    }

    for inv in &contracts.invariants {
        if matches!(
            self_recv,
            SelfReceiver::Ref | SelfReceiver::MutRef | SelfReceiver::Owned
        ) {
            entry_checks.push(emit_check("Invariant", &fn_name, inv));
            if cfg!(feature = "kani") {
                kani_entry_checks.push(emit_kani_check("Invariant", inv));
            }
        }
        if matches!(self_recv, SelfReceiver::Ref | SelfReceiver::MutRef) {
            exit_checks.push(emit_check("Invariant", &fn_name, inv));
            if cfg!(feature = "kani") {
                kani_exit_checks.push(emit_kani_check("Invariant", inv));
            }
        }
    }

    for req in &contracts.requires {
        entry_checks.push(emit_check("Requires", &fn_name, req));
        if cfg!(feature = "kani") {
            kani_entry_checks.push(emit_kani_check("Requires", req));
        }
    }

    let old_bindings: Vec<TokenStream> = old_extractor
        .bindings
        .iter()
        .map(|b| {
            let id = &b.ident;
            let expr = &b.expr;
            quote! {
                let #id = {
                    use ::rattle_contracts::__core::{CloneCapture as _, CopyCapture as _};
                    (&::rattle_contracts::__core::OldCapture(&(#expr))).__rattle_capture()
                };
            }
        })
        .collect();

    for ens in &contracts.ensures {
        exit_checks.push(emit_check("Ensures", &fn_name, ens));
        if cfg!(feature = "kani") {
            kani_exit_checks.push(emit_kani_check("Ensures", ens));
        }
    }

    let needs_old = !old_bindings.is_empty();
    let original_block = &item_fn.block;
    let is_async = item_fn.sig.asyncness.is_some();
    let is_unsafe = item_fn.sig.unsafety.is_some();

    let ret_annot = match &item_fn.sig.output {
        ReturnType::Default => quote!(),
        ReturnType::Type(_, ty) if returns_impl_trait(ty) => quote!(),
        ReturnType::Type(_, ty) => {
            let filled = fill_elided_lifetimes(ty);
            quote!(-> #filled)
        }
    };
    let ret_ty_annot = match &item_fn.sig.output {
        ReturnType::Default => quote!(),
        ReturnType::Type(_, ty) if returns_impl_trait(ty) => quote!(),
        ReturnType::Type(_, ty) => quote!(: #ty),
    };

    let body_call = if is_async {
        if is_unsafe {
            quote! {
                #[allow(unused_unsafe)]
                let ret #ret_ty_annot = async { unsafe #original_block }.await;
            }
        } else {
            quote! {
                let ret #ret_ty_annot = async { #original_block }.await;
            }
        }
    } else if is_unsafe {
        quote! {
            #[allow(unused_unsafe)]
            let ret = ::rattle_contracts::__core::__rattle_call_once(|| #ret_annot { unsafe #original_block });
        }
    } else {
        quote! {
            let ret = ::rattle_contracts::__core::__rattle_call_once(|| #ret_annot #original_block);
        }
    };

    let mut new_block: Block = if cfg!(feature = "kani") {
        let kani_entry_stmt = if kani_entry_checks.is_empty() {
            quote!()
        } else {
            quote! {
                #[cfg(kani)]
                {
                    #(#kani_entry_checks)*
                }
            }
        };
        let kani_exit_stmt = if kani_exit_checks.is_empty() {
            quote!()
        } else {
            quote! {
                #[cfg(kani)]
                {
                    #(#kani_exit_checks)*
                }
            }
        };
        if !needs_old {
            syn::parse_quote!({
                #kani_entry_stmt
                #[cfg(not(kani))]
                if ::rattle_contracts::__core::CHECKS_ENABLED {
                    #(#entry_checks)*
                }
                #body_call
                #kani_exit_stmt
                #[cfg(not(kani))]
                if ::rattle_contracts::__core::CHECKS_ENABLED {
                    #(#exit_checks)*
                }
                ret
            })
        } else {
            let old_tuple_idents: Vec<&syn::Ident> =
                old_extractor.bindings.iter().map(|b| &b.ident).collect();
            let old_none_tuple: Vec<TokenStream> = old_extractor
                .bindings
                .iter()
                .map(|_| quote!(::core::option::Option::None))
                .collect();
            syn::parse_quote!({
                #[cfg(kani)]
                let (#(#old_tuple_idents,)*) = {
                    #(#kani_entry_checks)*
                    #(#old_bindings)*
                    (#(#old_tuple_idents,)*)
                };
                #[cfg(not(kani))]
                let (#(#old_tuple_idents,)*) = if ::rattle_contracts::__core::CHECKS_ENABLED {
                    #(#entry_checks)*
                    #(#old_bindings)*
                    (#(::core::option::Option::Some(#old_tuple_idents),)*)
                } else {
                    (#(#old_none_tuple,)*)
                };
                #body_call
                #kani_exit_stmt
                #[cfg(not(kani))]
                if ::rattle_contracts::__core::CHECKS_ENABLED {
                    #(
                        let #old_tuple_idents = #old_tuple_idents
                            .expect("rattle internal error: old() snapshot missing when checks enabled");
                    )*
                    #(#exit_checks)*
                }
                ret
            })
        }
    } else if !needs_old {
        syn::parse_quote!({
            if ::rattle_contracts::__core::CHECKS_ENABLED {
                #(#entry_checks)*
            }
            #body_call
            if ::rattle_contracts::__core::CHECKS_ENABLED {
                #(#exit_checks)*
            }
            ret
        })
    } else {
        let old_tuple_idents: Vec<&syn::Ident> =
            old_extractor.bindings.iter().map(|b| &b.ident).collect();
        let old_none_tuple: Vec<TokenStream> = old_extractor
            .bindings
            .iter()
            .map(|_| quote!(::core::option::Option::None))
            .collect();
        syn::parse_quote!({
            let (#(#old_tuple_idents,)*) = if ::rattle_contracts::__core::CHECKS_ENABLED {
                #(#entry_checks)*
                #(#old_bindings)*
                (#(::core::option::Option::Some(#old_tuple_idents),)*)
            } else {
                (#(#old_none_tuple,)*)
            };
            #body_call
            if ::rattle_contracts::__core::CHECKS_ENABLED {
                #(
                    let #old_tuple_idents = #old_tuple_idents
                        .expect("rattle internal error: old() snapshot missing when checks enabled");
                )*
                #(#exit_checks)*
            }
            ret
        })
    };

    inject_hir_marker(&mut new_block, "__RATTLE_MARKER_CONTRACT");
    if cfg!(any(feature = "creusot", feature = "flux")) {
        let pure_block = original_block;
        let pure_cfg = match (cfg!(feature = "creusot"), cfg!(feature = "flux")) {
            (true, true) => quote!(any(creusot, flux)),
            (true, false) => quote!(creusot),
            (false, true) => quote!(flux),
            (false, false) => unreachable!(),
        };
        new_block = syn::parse_quote!({
            #[cfg(#pure_cfg)]
            #pure_block
            #[cfg(not(#pure_cfg))]
            #new_block
        });
    }
    *item_fn.block = new_block;

    if cfg!(any(
        feature = "kani",
        feature = "kani-contracts",
        feature = "creusot",
        feature = "flux"
    )) {
        item_fn
            .attrs
            .push(syn::parse_quote!(#[allow(unknown_lints, unexpected_cfgs)]));
    }

    if cfg!(feature = "creusot") {
        for req in &contracts.requires {
            let expr = creusot_lift_unsuffixed_ints(&req.expr);
            item_fn.attrs.push(syn::parse_quote!(
                #[cfg_attr(creusot, ::creusot_std::macros::requires(#expr))]
            ));
        }
        for ens in &pre_old_ensures {
            let creusot_ens =
                creusot_lift_unsuffixed_ints(&rename_bare_ident(&ens.expr, "ret", quote!(result)));
            item_fn.attrs.push(syn::parse_quote!(
                #[cfg_attr(creusot, ::creusot_std::macros::ensures(#creusot_ens))]
            ));
        }
    }

    if cfg!(feature = "flux") {
        if let Some(flux_attr) = crate::flux_lower::try_lower_flux_sig(
            &item_fn.sig,
            &contracts.requires,
            &pre_old_ensures,
            &contracts.invariants,
        ) {
            let attr: Attribute = syn::parse_quote!(#flux_attr);
            item_fn.attrs.push(attr);
        }
    }

    if cfg!(feature = "kani-contracts") {
        for req in &contracts.requires {
            let expr = &req.expr;
            item_fn.attrs.push(syn::parse_quote!(
                #[cfg_attr(kani, kani::requires(#expr))]
            ));
        }
        if let Some(ret_ty) = kani_ensures_ret_ty(&item_fn.sig.output) {
            for ens in &pre_old_ensures {
                let kani_ens = rename_bare_ident(&ens.expr, "ret", quote!((*__rattle_res)));
                item_fn.attrs.push(syn::parse_quote!(
                    #[cfg_attr(kani, kani::ensures(|__rattle_res: &#ret_ty| #kani_ens))]
                ));
            }
        }
    }

    #[cfg(feature = "core-contracts")]
    {
        for req in &contracts.requires {
            let expr = &req.expr;
            item_fn
                .attrs
                .push(syn::parse_quote!(#[::core::contracts::requires(#expr)]));
        }
        if !is_async {
            for ens_expr in &core_ensures_candidates {
                item_fn
                    .attrs
                    .push(syn::parse_quote!(#[::core::contracts::ensures(|ret| #ens_expr)]));
            }
        }
    }
    #[cfg(not(feature = "core-contracts"))]
    let _ = core_ensures_candidates;

    Ok(quote!(#item_fn))
}

/// Lowers `#[invariant(...)]` placed on a `struct`, `enum`, `impl`, or `fn`.
pub fn lower_invariant_item(attr: TokenStream, item: Item) -> syn::Result<TokenStream> {
    match item {
        Item::Fn(item_fn) => {
            let clause = parse_clause(attr, false)?;
            let mut contracts = ParsedContracts::default();
            contracts.invariants.push(clause);
            lower_fn(item_fn, contracts)
        }
        Item::Struct(mut item_struct) => {
            let mut clauses = vec![parse_clause(attr, false)?];
            collect_type_invariants(&mut item_struct.attrs, &mut clauses)?;
            let impl_block =
                build_type_invariant_impl(&item_struct.ident, &item_struct.generics, &clauses);
            Ok(quote! {
                #item_struct
                #impl_block
            })
        }
        Item::Enum(mut item_enum) => {
            let mut clauses = vec![parse_clause(attr, false)?];
            collect_type_invariants(&mut item_enum.attrs, &mut clauses)?;
            let impl_block =
                build_type_invariant_impl(&item_enum.ident, &item_enum.generics, &clauses);
            Ok(quote! {
                #item_enum
                #impl_block
            })
        }
        Item::Impl(mut item_impl) => {
            if !attr.is_empty() {
                return Err(syn::Error::new(
                    Span::call_site(),
                    "`#[invariant]` on an `impl` block takes no arguments (it enforces the type's `Invariant` trait impl)",
                ));
            }
            let mut new_items = Vec::with_capacity(item_impl.items.len());
            for it in item_impl.items.drain(..) {
                match it {
                    ImplItem::Fn(m) => {
                        let has_exempt = m
                            .attrs
                            .iter()
                            .any(|a| rattle_attr_name(a).as_deref() == Some("exempt"));
                        let is_const = m.sig.constness.is_some();
                        if has_exempt || is_const {
                            // Validate exempt attrs if present; skip runtime injection.
                            for a in &m.attrs {
                                if rattle_attr_name(a).as_deref() == Some("exempt") {
                                    let _ =
                                        parse_exempt_args(a.meta.require_list()?.tokens.clone())?;
                                }
                            }
                            new_items.push(ImplItem::Fn(m));
                        } else {
                            let synthetic = ItemFn {
                                attrs: m.attrs,
                                vis: m.vis,
                                sig: m.sig,
                                block: Box::new(m.block),
                            };
                            let lowered_ts = lower_fn_with_type_invariant(
                                synthetic,
                                ParsedContracts::default(),
                                true,
                            )?;
                            let lowered_fn: ItemFn = syn::parse2(lowered_ts)?;
                            new_items.push(ImplItem::Fn(syn::ImplItemFn {
                                attrs: lowered_fn.attrs,
                                vis: lowered_fn.vis,
                                defaultness: m.defaultness,
                                sig: lowered_fn.sig,
                                block: *lowered_fn.block,
                            }));
                        }
                    }
                    other => new_items.push(other),
                }
            }
            item_impl.items = new_items;
            Ok(quote!(#item_impl))
        }
        other => Err(syn::Error::new_spanned(
            other,
            "`#[invariant]` is supported on `struct`, `enum`, `impl`, and `fn` items",
        )),
    }
}

fn collect_type_invariants(
    attrs: &mut Vec<Attribute>,
    clauses: &mut Vec<Clause>,
) -> syn::Result<()> {
    let mut keep = Vec::with_capacity(attrs.len());
    for attr in attrs.drain(..) {
        if rattle_attr_name(&attr).as_deref() == Some("invariant") {
            let ts = attr.meta.require_list()?.tokens.clone();
            clauses.push(parse_clause(ts, false)?);
        } else {
            keep.push(attr);
        }
    }
    *attrs = keep;
    Ok(())
}

fn build_type_invariant_impl(
    ident: &syn::Ident,
    generics: &syn::Generics,
    clauses: &[Clause],
) -> TokenStream {
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let exprs: Vec<&Expr> = clauses.iter().map(|c| &c.expr).collect();
    let creusot_impl = if cfg!(feature = "creusot") {
        quote! {
            #[allow(unknown_lints, unexpected_cfgs)]
            #[cfg(creusot)]
            impl #impl_generics ::creusot_std::invariant::Invariant for #ident #ty_generics #where_clause {
                #[::creusot_std::macros::logic]
                fn invariant(self) -> bool {
                    #((#exprs))&&*
                }
            }
        }
    } else {
        quote!()
    };
    quote! {
        impl #impl_generics ::rattle_contracts::__core::Invariant for #ident #ty_generics #where_clause {
            fn check_invariant(&self) -> bool {
                #((#exprs))&&*
            }
        }
        #creusot_impl
    }
}

fn rename_bare_ident(expr: &Expr, target: &str, replacement: TokenStream) -> Expr {
    struct IdentRenamer<'a> {
        target: &'a str,
        replacement: TokenStream,
    }
    impl VisitMut for IdentRenamer<'_> {
        fn visit_expr_mut(&mut self, node: &mut Expr) {
            if let Expr::Path(ep) = node {
                if ep.qself.is_none()
                    && ep.path.segments.len() == 1
                    && ep.path.segments[0].ident == self.target
                    && ep.path.segments[0].arguments.is_empty()
                {
                    let rep = &self.replacement;
                    *node = syn::parse_quote!(#rep);
                    return;
                }
            }
            visit_mut::visit_expr_mut(self, node);
        }

        fn visit_expr_field_mut(&mut self, node: &mut syn::ExprField) {
            self.visit_expr_mut(&mut node.base);
        }
    }
    let mut cloned = expr.clone();
    IdentRenamer {
        target,
        replacement,
    }
    .visit_expr_mut(&mut cloned);
    cloned
}

fn kani_ensures_ret_ty(output: &ReturnType) -> Option<Type> {
    match output {
        ReturnType::Default => Some(syn::parse_quote!(())),
        ReturnType::Type(_, ty) => {
            if returns_impl_trait(ty) || has_elided_lifetime(ty) {
                None
            } else {
                Some((**ty).clone())
            }
        }
    }
}

fn has_elided_lifetime(ty: &Type) -> bool {
    struct ElidedFinder(bool);
    impl Visit<'_> for ElidedFinder {
        fn visit_type_reference(&mut self, node: &syn::TypeReference) {
            if node.lifetime.is_none() {
                self.0 = true;
            }
            visit::visit_type_reference(self, node);
        }
        fn visit_lifetime(&mut self, node: &syn::Lifetime) {
            if node.ident == "_" {
                self.0 = true;
            }
        }
    }
    let mut f = ElidedFinder(false);
    f.visit_type(ty);
    f.0
}

/// Validates `#[spec_fn]` signatures and bodies against basic impure constructs.
pub fn validate_spec_fn(mut item_fn: ItemFn) -> syn::Result<TokenStream> {
    if let Some(asyncness) = item_fn.sig.asyncness {
        return Err(syn::Error::new_spanned(
            asyncness,
            "`#[spec_fn]` must be synchronous and pure",
        ));
    }
    for input in &item_fn.sig.inputs {
        match input {
            FnArg::Receiver(r) if r.reference.is_some() && r.mutability.is_some() => {
                return Err(syn::Error::new_spanned(
                    r,
                    "`#[spec_fn]` cannot take `&mut self`",
                ));
            }
            FnArg::Typed(pt) => {
                let mut checker = MutRefFinder(None);
                checker.visit_type(&pt.ty);
                if let Some(span) = checker.0 {
                    return Err(syn::Error::new(
                        span,
                        "`#[spec_fn]` cannot take mutable references (`&mut`)",
                    ));
                }
            }
            _ => {}
        }
    }
    let mut unsafe_checker = UnsafeFinder(None);
    unsafe_checker.visit_block(&item_fn.block);
    if let Some(span) = unsafe_checker.0 {
        return Err(syn::Error::new(
            span,
            "`#[spec_fn]` cannot contain `unsafe` blocks",
        ));
    }
    inject_hir_marker(&mut item_fn.block, "__RATTLE_MARKER_SPEC_FN");
    Ok(quote!(#item_fn))
}

struct MutRefFinder(Option<Span>);
impl Visit<'_> for MutRefFinder {
    fn visit_type_reference(&mut self, node: &syn::TypeReference) {
        if self.0.is_none() && node.mutability.is_some() {
            self.0 = Some(node.span());
        }
        visit::visit_type_reference(self, node);
    }
}

struct UnsafeFinder(Option<Span>);
impl Visit<'_> for UnsafeFinder {
    fn visit_expr_unsafe(&mut self, node: &syn::ExprUnsafe) {
        if self.0.is_none() {
            self.0 = Some(node.unsafe_token.span());
        }
    }
}

/// Rewrites `#[loop_invariant(...)]` attributes on loops inside contracted functions.
struct LoopInvariantRewriter {
    fn_name: String,
    counter: usize,
    err: Option<syn::Error>,
}

impl LoopInvariantRewriter {
    fn new(fn_name: String) -> Self {
        Self {
            fn_name,
            counter: 0,
            err: None,
        }
    }

    fn take_loop_invariants(&mut self, attrs: &mut Vec<Attribute>) -> Vec<Clause> {
        let mut keep = Vec::with_capacity(attrs.len());
        let mut invs = Vec::new();
        for attr in attrs.drain(..) {
            if rattle_attr_name(&attr).as_deref() == Some("loop_invariant") {
                match attr.meta.require_list() {
                    Ok(list) => match parse_clause(list.tokens.clone(), false) {
                        Ok(c) => invs.push(c),
                        Err(e) => {
                            self.err = Some(e);
                            return Vec::new();
                        }
                    },
                    Err(e) => {
                        self.err = Some(e);
                        return Vec::new();
                    }
                }
            } else {
                keep.push(attr);
            }
        }
        *attrs = keep;
        invs
    }

    fn wrap_loop_body(
        &mut self,
        body: &mut Block,
        loop_label: &mut Option<syn::Label>,
        invs: &[Clause],
    ) {
        let id = self.counter;
        self.counter += 1;
        let orig_label_name = loop_label.as_ref().map(|l| l.name.ident.to_string());
        let outer_lifetime = match loop_label {
            Some(l) => l.name.clone(),
            None => {
                let lt = syn::Lifetime::new(&format!("'__rattle_loop_{id}"), Span::call_site());
                *loop_label = Some(syn::Label {
                    name: lt.clone(),
                    colon_token: syn::Token![:](Span::call_site()),
                });
                lt
            }
        };
        let iter_ident = syn::Ident::new(&format!("__rattle_iter_{id}"), Span::call_site());
        let iter_lifetime = syn::Lifetime::new(&format!("'__rattle_iter_{id}"), Span::call_site());
        let mut cr = LoopControlRewriter {
            iter_label: iter_ident,
            outer_lifetime,
            orig_outer_label: orig_label_name,
            depth: 0,
        };
        cr.visit_block_mut(body);
        let checks_block = emit_loop_checks_block(&self.fn_name, invs);
        let inner_stmts = &body.stmts;
        *body = syn::parse_quote!({
            #iter_lifetime: {
                #(#inner_stmts)*
            }
            #checks_block
        });
    }
}

fn emit_loop_checks_block(fn_name: &str, invs: &[Clause]) -> TokenStream {
    let checks: Vec<TokenStream> = invs
        .iter()
        .map(|c| emit_check("LoopInvariant", fn_name, c))
        .collect();
    if cfg!(feature = "kani") {
        let kani_checks: Vec<TokenStream> = invs
            .iter()
            .map(|c| emit_kani_check("LoopInvariant", c))
            .collect();
        quote! {
            #[allow(unknown_lints, unexpected_cfgs)]
            {
                #[cfg(kani)]
                {
                    #(#kani_checks)*
                }
                #[cfg(not(kani))]
                if ::rattle_contracts::__core::CHECKS_ENABLED {
                    #(#checks)*
                }
            }
        }
    } else {
        quote! {
            if ::rattle_contracts::__core::CHECKS_ENABLED {
                #(#checks)*
            }
        }
    }
}

impl VisitMut for LoopInvariantRewriter {
    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        if self.err.is_some() {
            return;
        }
        // Visit nested expressions first so inner loop invariants are processed cleanly.
        visit_mut::visit_expr_mut(self, expr);
        if self.err.is_some() {
            return;
        }

        let invs = match expr {
            Expr::Loop(l) => self.take_loop_invariants(&mut l.attrs),
            Expr::While(w) => self.take_loop_invariants(&mut w.attrs),
            Expr::ForLoop(f) => self.take_loop_invariants(&mut f.attrs),
            _ => return,
        };
        if self.err.is_some() || invs.is_empty() {
            return;
        }

        let is_unit_loop = matches!(expr, Expr::While(_) | Expr::ForLoop(_));
        let orig_loop = if cfg!(feature = "creusot") && is_unit_loop {
            Some(expr.clone())
        } else {
            None
        };

        match expr {
            Expr::Loop(l) => self.wrap_loop_body(&mut l.body, &mut l.label, &invs),
            Expr::While(w) => self.wrap_loop_body(&mut w.body, &mut w.label, &invs),
            Expr::ForLoop(f) => self.wrap_loop_body(&mut f.body, &mut f.label, &invs),
            _ => unreachable!(),
        }

        let checks_block = emit_loop_checks_block(&self.fn_name, &invs);
        let loop_expr = expr.clone();
        if let Some(orig) = orig_loop {
            let inv_attrs: Vec<TokenStream> = invs
                .iter()
                .map(|c| {
                    let e = &c.expr;
                    quote!(#[cfg_attr(creusot, ::creusot_std::macros::invariant(#e))])
                })
                .collect();
            *expr = syn::parse_quote!({
                #[allow(unknown_lints, unexpected_cfgs)]
                {
                    #[cfg(creusot)]
                    {
                        #(#inv_attrs)*
                        #orig;
                    }
                    #[cfg(not(creusot))]
                    {
                        #checks_block
                        #[allow(unused_labels)]
                        let __rattle_loop_val = #loop_expr;
                        #checks_block
                        __rattle_loop_val
                    }
                }
            });
        } else {
            // `loop { ... }` may evaluate to a non-unit `break` value, so statement-position
            // `#[cfg_attr(creusot, ::creusot_contracts::invariant(...))]` is skipped to avoid E0658.
            *expr = syn::parse_quote!({
                #checks_block
                #[allow(unused_labels)]
                let __rattle_loop_val = #loop_expr;
                #checks_block
                __rattle_loop_val
            });
        }
    }

    fn visit_stmt_mut(&mut self, stmt: &mut Stmt) {
        visit_mut::visit_stmt_mut(self, stmt);
    }
}

struct LoopControlRewriter {
    iter_label: syn::Ident,
    outer_lifetime: syn::Lifetime,
    orig_outer_label: Option<String>,
    depth: usize,
}

impl VisitMut for LoopControlRewriter {
    fn visit_expr_loop_mut(&mut self, node: &mut syn::ExprLoop) {
        self.depth += 1;
        visit_mut::visit_expr_loop_mut(self, node);
        self.depth -= 1;
    }

    fn visit_expr_while_mut(&mut self, node: &mut syn::ExprWhile) {
        self.depth += 1;
        visit_mut::visit_expr_while_mut(self, node);
        self.depth -= 1;
    }

    fn visit_expr_for_loop_mut(&mut self, node: &mut syn::ExprForLoop) {
        self.depth += 1;
        visit_mut::visit_expr_for_loop_mut(self, node);
        self.depth -= 1;
    }

    fn visit_expr_mut(&mut self, node: &mut Expr) {
        if let Expr::Continue(c) = node {
            let matches_target = match &c.label {
                None => self.depth == 0,
                Some(lt) => self
                    .orig_outer_label
                    .as_deref()
                    .is_some_and(|ol| lt.ident == ol),
            };
            if matches_target {
                let lt = syn::Lifetime {
                    apostrophe: c.continue_token.span(),
                    ident: self.iter_label.clone(),
                };
                *node = syn::parse_quote!(break #lt);
                return;
            }
        }
        if let Expr::Break(b) = node {
            if b.label.is_none() && self.depth == 0 {
                // Visit any break value expression first (in case it contains nested loops).
                visit_mut::visit_expr_break_mut(self, b);
                b.label = Some(syn::Lifetime {
                    apostrophe: b.break_token.span(),
                    ident: self.outer_lifetime.ident.clone(),
                });
                return;
            }
        }
        visit_mut::visit_expr_mut(self, node);
    }
}

/// Converts unsuffixed integer literals to `(#lit).into()` inside Pearlite binary
/// expressions where the sibling is not also an unsuffixed integer literal, matching
/// Creusot v0.16 (`Int: Into<$int>`).
fn creusot_lift_unsuffixed_ints(expr: &Expr) -> Expr {
    let mut out = expr.clone();
    CreusotIntLifter.visit_expr_mut(&mut out);
    out
}

fn is_unsuffixed_int_expr(expr: &Expr) -> bool {
    match expr {
        Expr::Lit(el) => matches!(&el.lit, syn::Lit::Int(li) if li.suffix().is_empty()),
        Expr::Unary(eu) if matches!(eu.op, syn::UnOp::Neg(_)) => is_unsuffixed_int_expr(&eu.expr),
        Expr::Group(g) => is_unsuffixed_int_expr(&g.expr),
        _ => false,
    }
}

struct CreusotIntLifter;

impl VisitMut for CreusotIntLifter {
    fn visit_expr_mut(&mut self, node: &mut Expr) {
        if let Expr::Binary(b) = node {
            let left_lit = is_unsuffixed_int_expr(&b.left);
            let right_lit = is_unsuffixed_int_expr(&b.right);
            if left_lit && !right_lit {
                let l = &*b.left;
                *b.left = syn::parse_quote!((#l).into());
                self.visit_expr_mut(&mut b.right);
                return;
            }
            if right_lit && !left_lit {
                let r = &*b.right;
                *b.right = syn::parse_quote!((#r).into());
                self.visit_expr_mut(&mut b.left);
                return;
            }
        }
        visit_mut::visit_expr_mut(self, node);
    }
}

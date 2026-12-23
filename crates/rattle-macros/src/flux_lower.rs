use proc_macro2::TokenStream;
use quote::quote;
use syn::{BinOp, Expr, FnArg, Lit, Pat, ReturnType, Signature, Type, UnOp};

use crate::parse::Clause;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParamKind {
    Scalar,
    Slice,
}

struct FluxParam<'a> {
    ident: &'a syn::Ident,
    ty: &'a Type,
    kind: ParamKind,
    refinements: Vec<TokenStream>,
}

/// Attempts to lower a contracted function's signature and clauses into a
/// `#[cfg_attr(flux, ::flux_rs::sig(...))]` attribute for the sound refinement subset.
///
/// Returns `None` if any part of the signature or any clause falls outside the
/// supported subset (never emits a weakened partial refinement signature).
pub fn try_lower_flux_sig(
    sig: &Signature,
    requires: &[Clause],
    ensures: &[Clause],
    invariants: &[Clause],
) -> Option<TokenStream> {
    if requires.is_empty() && ensures.is_empty() {
        return None;
    }
    if !invariants.is_empty() {
        return None;
    }
    if sig.asyncness.is_some()
        || sig.unsafety.is_some()
        || sig.constness.is_some()
        || sig.abi.is_some()
        || sig.variadic.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
    {
        return None;
    }

    let mut params = Vec::with_capacity(sig.inputs.len());
    for arg in &sig.inputs {
        let pt = match arg {
            FnArg::Typed(pt) => pt,
            FnArg::Receiver(_) => return None,
        };
        let ident = match &*pt.pat {
            Pat::Ident(pi) if pi.by_ref.is_none() && pi.subpat.is_none() => &pi.ident,
            _ => return None,
        };
        let kind = classify_param_type(&pt.ty)?;
        params.push(FluxParam {
            ident,
            ty: &pt.ty,
            kind,
            refinements: Vec::new(),
        });
    }

    let ret_ty: Option<&Type> = match &sig.output {
        ReturnType::Default => {
            if !ensures.is_empty() {
                return None;
            }
            None
        }
        ReturnType::Type(_, ty) => {
            if is_unit_type(ty) {
                if !ensures.is_empty() {
                    return None;
                }
                None
            } else if is_scalar_type(ty) {
                Some(&**ty)
            } else {
                return None;
            }
        }
    };

    for req in requires {
        let mut max_param_idx: Option<usize> = None;
        let lowered = lower_flux_expr(&req.expr, &params, false, &mut max_param_idx)?;
        let target_idx = match max_param_idx {
            Some(idx) => idx,
            None => {
                if params.is_empty() {
                    return None;
                }
                0
            }
        };
        params[target_idx].refinements.push(lowered);
    }

    let mut lowered_ensures = Vec::with_capacity(ensures.len());
    for ens in ensures {
        let mut dummy = None;
        let lowered = lower_flux_expr(&ens.expr, &params, true, &mut dummy)?;
        lowered_ensures.push(lowered);
    }

    let param_tokens: Vec<TokenStream> = params
        .iter()
        .map(|p| {
            let id = p.ident;
            let ty = p.ty;
            if p.refinements.is_empty() {
                quote!(#id: #ty)
            } else {
                let preds = join_conjunction(&p.refinements);
                quote!(#id: #ty{#preds})
            }
        })
        .collect();

    let ret_tokens = match ret_ty {
        None => quote!(),
        Some(ty) => {
            if lowered_ensures.is_empty() {
                quote!(-> #ty)
            } else {
                let preds = join_conjunction(&lowered_ensures);
                quote!(-> #ty{v: #preds})
            }
        }
    };

    Some(quote! {
        #[cfg_attr(flux, ::flux_rs::sig(fn(#(#param_tokens),*) #ret_tokens))]
    })
}

fn join_conjunction(preds: &[TokenStream]) -> TokenStream {
    let mut out = preds[0].clone();
    for pred in &preds[1..] {
        out = quote!(#out && #pred);
    }
    out
}

fn classify_param_type(ty: &Type) -> Option<ParamKind> {
    if is_scalar_type(ty) {
        return Some(ParamKind::Scalar);
    }
    if let Type::Reference(tr) = ty {
        if tr.lifetime.is_none() {
            if let Type::Slice(ts) = &*tr.elem {
                if is_concrete_slice_elem(&ts.elem) {
                    return Some(ParamKind::Slice);
                }
            }
        }
    }
    None
}

fn is_concrete_slice_elem(ty: &Type) -> bool {
    match ty {
        Type::Path(tp) => {
            tp.qself.is_none() && tp.path.segments.iter().all(|s| s.arguments.is_empty())
        }
        Type::Tuple(t) => t.elems.iter().all(is_concrete_slice_elem),
        Type::Array(a) => is_concrete_slice_elem(&a.elem),
        _ => false,
    }
}

fn is_unit_type(ty: &Type) -> bool {
    matches!(ty, Type::Tuple(t) if t.elems.is_empty())
}

fn is_scalar_type(ty: &Type) -> bool {
    let tp = match ty {
        Type::Path(tp) if tp.qself.is_none() && tp.path.segments.len() == 1 => tp,
        _ => return false,
    };
    let seg = &tp.path.segments[0];
    if !seg.arguments.is_empty() {
        return false;
    }
    matches!(
        seg.ident.to_string().as_str(),
        "i8" | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "bool"
    )
}

fn find_param(params: &[FluxParam<'_>], ident: &syn::Ident) -> Option<(usize, ParamKind)> {
    for (idx, p) in params.iter().enumerate() {
        if p.ident == ident {
            return Some((idx, p.kind));
        }
    }
    None
}

fn update_max(slot: &mut Option<usize>, idx: usize) {
    match *slot {
        Some(prev) if prev >= idx => {}
        _ => *slot = Some(idx),
    }
}

fn lower_flux_expr(
    expr: &Expr,
    params: &[FluxParam<'_>],
    allow_ret: bool,
    max_param_idx: &mut Option<usize>,
) -> Option<TokenStream> {
    match expr {
        Expr::Lit(el) => match &el.lit {
            Lit::Bool(b) => Some(quote!(#b)),
            Lit::Int(li) => {
                if li.suffix().is_empty() {
                    Some(quote!(#li))
                } else {
                    let unsuffixed = syn::LitInt::new(li.base10_digits(), li.span());
                    Some(quote!(#unsuffixed))
                }
            }
            _ => None,
        },
        Expr::Path(ep) => {
            if ep.qself.is_some() {
                return None;
            }
            if ep.path.segments.len() == 2 {
                let s0 = &ep.path.segments[0];
                let s1 = &ep.path.segments[1];
                if !s0.arguments.is_empty() || !s1.arguments.is_empty() {
                    return None;
                }
                return lower_int_bound_const(
                    &s0.ident.to_string(),
                    &s1.ident.to_string(),
                    ep.path.segments[1].ident.span(),
                );
            }
            if ep.path.segments.len() != 1 {
                return None;
            }
            let seg = &ep.path.segments[0];
            if !seg.arguments.is_empty() {
                return None;
            }
            let ident = &seg.ident;
            if allow_ret && ident == "ret" {
                return Some(quote!(v));
            }
            let (idx, kind) = find_param(params, ident)?;
            if kind != ParamKind::Scalar {
                return None;
            }
            update_max(max_param_idx, idx);
            Some(quote!(#ident))
        }
        Expr::Paren(ep) => {
            let inner = lower_flux_expr(&ep.expr, params, allow_ret, max_param_idx)?;
            Some(quote!((#inner)))
        }
        Expr::Unary(eu) => {
            let op = match eu.op {
                UnOp::Not(_) => quote!(!),
                UnOp::Neg(_) => quote!(-),
                _ => return None,
            };
            let inner = lower_flux_expr(&eu.expr, params, allow_ret, max_param_idx)?;
            Some(quote!(#op #inner))
        }
        Expr::Binary(eb) => {
            let op = match eb.op {
                BinOp::Eq(_) => quote!(==),
                BinOp::Ne(_) => quote!(!=),
                BinOp::Lt(_) => quote!(<),
                BinOp::Le(_) => quote!(<=),
                BinOp::Gt(_) => quote!(>),
                BinOp::Ge(_) => quote!(>=),
                BinOp::And(_) => quote!(&&),
                BinOp::Or(_) => quote!(||),
                BinOp::Add(_) => quote!(+),
                BinOp::Sub(_) => quote!(-),
                BinOp::Mul(_) => quote!(*),
                BinOp::Div(_) => quote!(/),
                BinOp::Rem(_) => quote!(%),
                _ => return None,
            };
            let lhs = lower_flux_expr(&eb.left, params, allow_ret, max_param_idx)?;
            let rhs = lower_flux_expr(&eb.right, params, allow_ret, max_param_idx)?;
            Some(quote!(#lhs #op #rhs))
        }
        Expr::MethodCall(mc) => {
            if mc.method != "len" || !mc.args.is_empty() || mc.turbofish.is_some() {
                return None;
            }
            let recv_path = match &*mc.receiver {
                Expr::Path(p)
                    if p.qself.is_none()
                        && p.path.segments.len() == 1
                        && p.path.segments[0].arguments.is_empty() =>
                {
                    &p.path.segments[0].ident
                }
                _ => return None,
            };
            let (idx, kind) = find_param(params, recv_path)?;
            if kind != ParamKind::Slice {
                return None;
            }
            update_max(max_param_idx, idx);
            Some(quote!(len(#recv_path)))
        }
        _ => None,
    }
}

fn lower_int_bound_const(ty: &str, name: &str, span: proc_macro2::Span) -> Option<TokenStream> {
    let val = match (ty, name) {
        ("u8", "MIN") | ("u16", "MIN") | ("u32", "MIN") | ("u64", "MIN") | ("u128", "MIN") => "0",
        ("u8", "MAX") => "255",
        ("u16", "MAX") => "65535",
        ("u32", "MAX") => "4294967295",
        ("u64", "MAX") => "18446744073709551615",
        ("u128", "MAX") => "340282366920938463463374607431768211455",
        ("i8", "MIN") => "-128",
        ("i8", "MAX") => "127",
        ("i16", "MIN") => "-32768",
        ("i16", "MAX") => "32767",
        ("i32", "MIN") => "-2147483648",
        ("i32", "MAX") => "2147483647",
        ("i64", "MIN") => "-9223372036854775808",
        ("i64", "MAX") => "9223372036854775807",
        ("i128", "MIN") => "-170141183460469231731687303715884105728",
        ("i128", "MAX") => "170141183460469231731687303715884105727",
        _ => return None,
    };
    if let Some(pos) = val.strip_prefix('-') {
        let lit = syn::LitInt::new(pos, span);
        Some(quote!(-#lit))
    } else {
        let lit = syn::LitInt::new(val, span);
        Some(quote!(#lit))
    }
}

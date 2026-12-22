use proc_macro::TokenStream;
use syn::parse_macro_input;

mod flux_lower;
mod lower;
mod parse;

use parse::{parse_clause, parse_contract_args, parse_exempt_args, ParsedContracts};

/// Unified contract attribute combining `requires(...)`, `ensures(...)`,
/// `ok_ensures(...)`, `err_ensures(...)`, `some_ensures(...)`, `none_ensures(...)`,
/// `invariant(...)`, and optional `spec(...)` references in a single pass.
#[proc_macro_attribute]
pub fn contract(attr: TokenStream, item: TokenStream) -> TokenStream {
    let parsed = match parse_contract_args(attr.into()) {
        Ok(p) => p,
        Err(err) => return err.into_compile_error().into(),
    };
    let item_fn = parse_macro_input!(item as syn::ItemFn);
    match lower::lower_fn(item_fn, parsed) {
        Ok(ts) => ts.into(),
        Err(err) => err.into_compile_error().into(),
    }
}

/// Precondition checked before function body execution.
#[proc_macro_attribute]
pub fn requires(attr: TokenStream, item: TokenStream) -> TokenStream {
    let clause = match parse_clause(attr.into(), false) {
        Ok(c) => c,
        Err(err) => return err.into_compile_error().into(),
    };
    let item_fn = parse_macro_input!(item as syn::ItemFn);
    let mut parsed = ParsedContracts::default();
    parsed.requires.push(clause);
    match lower::lower_fn(item_fn, parsed) {
        Ok(ts) => ts.into(),
        Err(err) => err.into_compile_error().into(),
    }
}

/// Postcondition checked after function body execution (supports `ret`, `old(...)`, and `=>`).
#[proc_macro_attribute]
pub fn ensures(attr: TokenStream, item: TokenStream) -> TokenStream {
    let clause = match parse_clause(attr.into(), true) {
        Ok(c) => c,
        Err(err) => return err.into_compile_error().into(),
    };
    let item_fn = parse_macro_input!(item as syn::ItemFn);
    let mut parsed = ParsedContracts::default();
    parsed.ensures.push(clause);
    match lower::lower_fn(item_fn, parsed) {
        Ok(ts) => ts.into(),
        Err(err) => err.into_compile_error().into(),
    }
}

/// Type or method invariant.
///
/// - On `struct` / `enum`: implements `rattle_contracts::Invariant`.
/// - On `impl` block: injects entry/exit invariant checks into methods (and exit checks on constructors returning `Self`).
/// - On `fn` / method: checks the given invariant expression on entry and exit.
#[proc_macro_attribute]
pub fn invariant(attr: TokenStream, item: TokenStream) -> TokenStream {
    let item_parsed = match syn::parse::<syn::Item>(item) {
        Ok(it) => it,
        Err(err) => return err.into_compile_error().into(),
    };
    match lower::lower_invariant_item(attr.into(), item_parsed) {
        Ok(ts) => ts.into(),
        Err(err) => err.into_compile_error().into(),
    }
}

/// Loop invariant attribute recognized inside contracted functions.
///
/// On stable Rust, attribute proc-macros cannot run directly on loop expressions.
/// Placing `#[loop_invariant(...)]` inside a `#[contract]`, `#[requires]`, or `#[ensures]`
/// function lets the enclosing macro strip and lower it safely.
#[proc_macro_attribute]
pub fn loop_invariant(_attr: TokenStream, _item: TokenStream) -> TokenStream {
    syn::Error::new(
        proc_macro2::Span::call_site(),
        "`#[loop_invariant(...)]` must be placed on a loop inside a `#[contract]`, `#[requires]`, or `#[ensures]` function (or use `rattle_contracts::loop_check!(expr)` for standalone loops)",
    )
    .into_compile_error()
    .into()
}

/// Marks a module as a pure specification twin (Rattle-style `specs/`).
#[proc_macro_attribute]
pub fn spec(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty() {
        return syn::Error::new(
            proc_macro2::Span::call_site(),
            "`#[spec]` does not take arguments",
        )
        .into_compile_error()
        .into();
    }
    item
}

/// Marks a pure abstract specification helper function.
/// Rejects `&mut` parameters, `async`, and `unsafe` blocks in the body.
#[proc_macro_attribute]
pub fn spec_fn(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty() {
        return syn::Error::new(
            proc_macro2::Span::call_site(),
            "`#[spec_fn]` does not take arguments",
        )
        .into_compile_error()
        .into();
    }
    let item_fn = parse_macro_input!(item as syn::ItemFn);
    match lower::validate_spec_fn(item_fn) {
        Ok(ts) => ts.into(),
        Err(err) => err.into_compile_error().into(),
    }
}

/// Marks a module, type, or function as an opaque contract boundary.
/// Enforced by `cargo rattle-contracts check` and spotlighted in `contracts-manifest.json` diffs.
#[proc_macro_attribute]
pub fn opaque(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty() {
        return syn::Error::new(
            proc_macro2::Span::call_site(),
            "`#[opaque]` does not take arguments",
        )
        .into_compile_error()
        .into();
    }
    item
}

/// Justified contract exemption marker (validated at compile time and audited by `cargo-rattle-contracts`).
#[proc_macro_attribute]
pub fn exempt(attr: TokenStream, item: TokenStream) -> TokenStream {
    if let Err(err) = parse_exempt_args(attr.into()) {
        return err.into_compile_error().into();
    }
    match syn::parse::<syn::ItemFn>(item.clone()) {
        Ok(mut item_fn) => {
            lower::inject_hir_marker(&mut item_fn.block, "__RATTLE_MARKER_EXEMPT");
            quote::quote!(#item_fn).into()
        }
        Err(_) => item,
    }
}

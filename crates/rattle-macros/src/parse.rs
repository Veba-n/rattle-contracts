use proc_macro2::{Delimiter, Group, Punct, Spacing, Span, TokenStream, TokenTree};
use quote::quote;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::visit_mut::{self, VisitMut};

#[derive(Clone)]
pub struct Clause {
    pub expr: syn::Expr,
    pub rendered: String,
    pub message: Option<syn::LitStr>,
    pub span: Span,
}

#[derive(Default, Clone)]
pub struct ParsedContracts {
    pub requires: Vec<Clause>,
    pub ensures: Vec<Clause>,
    pub invariants: Vec<Clause>,
    pub specs: Vec<String>,
}

#[allow(dead_code)]
pub struct ExemptArgs {
    pub reason: syn::LitStr,
    pub owner: Option<syn::LitStr>,
    pub expires: Option<syn::LitStr>,
}

/// Renders token stream concisely for diagnostics and manifest output.
pub fn render_tokens(tokens: &TokenStream) -> String {
    let raw = tokens.to_string();
    let mut out = String::with_capacity(raw.len());
    for part in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

/// Splits top-level comma (depth 0) into expression tokens and optional trailing message tokens.
fn split_clause_and_message(tokens: TokenStream) -> (TokenStream, Option<TokenStream>) {
    let tts: Vec<TokenTree> = tokens.into_iter().collect();
    for (i, tt) in tts.iter().enumerate() {
        if let TokenTree::Punct(p) = tt {
            if p.as_char() == ',' {
                let expr_ts: TokenStream = tts[..i].iter().cloned().collect();
                let rest: TokenStream = tts[i + 1..].iter().cloned().collect();
                if rest.is_empty() {
                    return (expr_ts, None);
                }
                return (expr_ts, Some(rest));
            }
        }
    }
    (tts.into_iter().collect(), None)
}

const MAX_NESTING_DEPTH: usize = 64;

/// Rewrites right-associative short-circuit implication `a => b` into `(!(a) || (b))`.
/// Descends into parentheses `(...)`, but NOT into braces `{...}` so `match` arms are preserved.
pub fn rewrite_implication(tokens: TokenStream) -> syn::Result<TokenStream> {
    rewrite_implication_bounded(tokens, 0)
}

fn rewrite_implication_bounded(tokens: TokenStream, depth: usize) -> syn::Result<TokenStream> {
    if depth > MAX_NESTING_DEPTH {
        return Err(syn::Error::new(
            Span::call_site(),
            "contract expression nesting exceeds maximum depth (64)",
        ));
    }
    let tts: Vec<TokenTree> = tokens.into_iter().collect();
    // First find first top-level `=>`.
    let mut split_idx: Option<usize> = None;
    for i in 0..tts.len() {
        if let TokenTree::Punct(p) = &tts[i] {
            if p.as_char() == '='
                && p.spacing() == Spacing::Joint
                && matches!(tts.get(i + 1), Some(TokenTree::Punct(q)) if q.as_char() == '>')
            {
                split_idx = Some(i);
                break;
            }
        }
    }

    if let Some(idx) = split_idx {
        let arrow_span = tts[idx].span();
        let lhs_raw: TokenStream = tts[..idx].iter().cloned().collect();
        let rhs_raw: TokenStream = tts[idx + 2..].iter().cloned().collect();
        if lhs_raw.is_empty() {
            return Err(syn::Error::new(
                arrow_span,
                "expected premise expression before `=>`",
            ));
        }
        if rhs_raw.is_empty() {
            return Err(syn::Error::new(
                arrow_span,
                "expected conclusion expression after `=>`",
            ));
        }
        let lhs = rewrite_implication_bounded(lhs_raw, depth + 1)?;
        let rhs = rewrite_implication_bounded(rhs_raw, depth + 1)?;
        return Ok(quote! { (!(#lhs) || (#rhs)) });
    }

    // No top-level `=>`; recurse into parenthesized groups only.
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

/// Parses a single contract clause (`expr [, "optional message"]`).
pub fn parse_clause(tokens: TokenStream, allow_old: bool) -> syn::Result<Clause> {
    if tokens.is_empty() {
        return Err(syn::Error::new(
            Span::call_site(),
            "expected contract expression",
        ));
    }
    let span = tokens
        .clone()
        .into_iter()
        .next()
        .map_or_else(Span::call_site, |tt| tt.span());
    let (expr_raw, msg_raw) = split_clause_and_message(tokens);
    if expr_raw.is_empty() {
        return Err(syn::Error::new(span, "expected contract expression"));
    }
    let rendered = render_tokens(&expr_raw);
    let rewritten = rewrite_implication(expr_raw)?;
    let expr: syn::Expr = syn::parse2(rewritten)?;

    if !allow_old {
        let mut checker = OldForbidChecker { err: None };
        checker.visit_expr(&expr);
        if let Some(err) = checker.err {
            return Err(err);
        }
    }

    let mut purity = CompileTimePurityChecker { err: None };
    purity.visit_expr(&expr);
    if let Some(err) = purity.err {
        return Err(err);
    }

    let message = match msg_raw {
        None => None,
        Some(ms) => {
            // Strip an optional single trailing comma.
            let mut m_tts: Vec<TokenTree> = ms.into_iter().collect();
            if matches!(m_tts.last(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                m_tts.pop();
            }
            let cleaned: TokenStream = m_tts.into_iter().collect();
            Some(syn::parse2::<syn::LitStr>(cleaned)?)
        }
    };

    Ok(Clause {
        expr,
        rendered,
        message,
        span,
    })
}

/// Parses `#[contract(requires(...), ensures(...), invariant(...), spec(...))]`.
pub fn parse_contract_args(tokens: TokenStream) -> syn::Result<ParsedContracts> {
    let mut parsed = ParsedContracts::default();
    if tokens.is_empty() {
        return Err(syn::Error::new(
            Span::call_site(),
            "`#[contract(...)]` requires at least one clause (`requires`, `ensures`, `invariant`, or `spec`)",
        ));
    }
    let tts: Vec<TokenTree> = tokens.into_iter().collect();
    let mut i = 0usize;
    while i < tts.len() {
        let ident = match &tts[i] {
            TokenTree::Ident(id) => id.clone(),
            other => {
                return Err(syn::Error::new(
                    other.span(),
                    "expected `requires`, `ensures`, `invariant`, or `spec`",
                ));
            }
        };
        i += 1;
        let group = match tts.get(i) {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => g.clone(),
            Some(other) => {
                return Err(syn::Error::new(
                    other.span(),
                    format!("expected `(...)` after `{ident}`"),
                ));
            }
            None => {
                return Err(syn::Error::new(
                    ident.span(),
                    format!("expected `(...)` after `{ident}`"),
                ));
            }
        };
        i += 1;
        match ident.to_string().as_str() {
            "requires" => parsed.requires.push(parse_clause(group.stream(), false)?),
            "ensures" => parsed.ensures.push(parse_clause(group.stream(), true)?),
            "ok_ensures" => parsed.ensures.push(parse_variant_ensures(
                group.stream(),
                "is_ok",
                "ok_ensures",
            )?),
            "err_ensures" => parsed.ensures.push(parse_variant_ensures(
                group.stream(),
                "is_err",
                "err_ensures",
            )?),
            "some_ensures" => parsed.ensures.push(parse_variant_ensures(
                group.stream(),
                "is_some",
                "some_ensures",
            )?),
            "none_ensures" => parsed.ensures.push(parse_variant_ensures(
                group.stream(),
                "is_none",
                "none_ensures",
            )?),
            "invariant" => parsed.invariants.push(parse_clause(group.stream(), false)?),
            "spec" => {
                let spec_str = render_tokens(&group.stream());
                if spec_str.is_empty() {
                    return Err(syn::Error::new(
                        group.span(),
                        "expected specification reference inside `spec(...)`",
                    ));
                }
                parsed.specs.push(spec_str);
            }
            other => {
                return Err(syn::Error::new_spanned(
                    &ident,
                    format!(
                        "unknown contract clause `{other}`; expected `requires`, `ensures`, `ok_ensures`, `err_ensures`, `some_ensures`, `none_ensures`, `invariant`, or `spec`"
                    ),
                ));
            }
        }
        if let Some(TokenTree::Punct(p)) = tts.get(i) {
            if p.as_char() == ',' {
                i += 1;
            } else {
                return Err(syn::Error::new(p.span(), "expected `,` between clauses"));
            }
        }
    }
    Ok(parsed)
}

fn parse_variant_ensures(tokens: TokenStream, predicate: &str, label: &str) -> syn::Result<Clause> {
    let inner = parse_clause(tokens, true)?;
    let pred_ident = syn::Ident::new(predicate, inner.span);
    let inner_expr = inner.expr;
    let wrapped: syn::Expr = syn::parse_quote!((!ret.#pred_ident() || (#inner_expr)));
    Ok(Clause {
        expr: wrapped,
        rendered: format!("{label}({})", inner.rendered),
        message: inner.message,
        span: inner.span,
    })
}

pub fn parse_exempt_args(tokens: TokenStream) -> syn::Result<ExemptArgs> {
    if tokens.is_empty() {
        return Err(syn::Error::new(
            Span::call_site(),
            "`#[exempt(...)]` requires `reason = \"...\"`",
        ));
    }
    let parser =
        syn::punctuated::Punctuated::<syn::MetaNameValue, syn::Token![,]>::parse_terminated;
    let pairs = syn::parse::Parser::parse2(parser, tokens)?;
    let mut reason: Option<syn::LitStr> = None;
    let mut owner: Option<syn::LitStr> = None;
    let mut expires: Option<syn::LitStr> = None;

    for pair in pairs {
        let key = pair
            .path
            .get_ident()
            .map(ToString::to_string)
            .ok_or_else(|| syn::Error::new_spanned(&pair.path, "expected simple key name"))?;
        let lit = match &pair.value {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) => s.clone(),
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    format!("expected string literal for `{key}`"),
                ));
            }
        };
        match key.as_str() {
            "reason" => {
                if lit.value().trim().is_empty() {
                    return Err(syn::Error::new_spanned(&lit, "`reason` cannot be empty"));
                }
                reason = Some(lit);
            }
            "owner" => owner = Some(lit),
            "expires" => {
                if !is_valid_iso_date(&lit.value()) {
                    return Err(syn::Error::new_spanned(
                        &lit,
                        "`expires` must use `YYYY-MM-DD` format",
                    ));
                }
                expires = Some(lit);
            }
            other => {
                return Err(syn::Error::new_spanned(
                    &pair.path,
                    format!(
                        "unknown `#[exempt]` key `{other}`; expected `reason`, `owner`, or `expires`"
                    ),
                ));
            }
        }
    }

    let reason = reason.ok_or_else(|| {
        syn::Error::new(
            Span::call_site(),
            "`#[exempt(...)]` requires `reason = \"...\"`",
        )
    })?;
    Ok(ExemptArgs {
        reason,
        owner,
        expires,
    })
}

fn is_valid_iso_date(s: &str) -> bool {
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

/// Extracted `old(expr)` pre-body snapshot binding.
pub struct OldBinding {
    pub ident: syn::Ident,
    pub expr: syn::Expr,
}

/// Replaces `old(expr)` calls in `ensures` clauses with `__rattle_old_N` bindings.
pub struct OldExtractor {
    pub bindings: Vec<OldBinding>,
    seen: Vec<(String, syn::Ident)>,
    pub err: Option<syn::Error>,
}

impl OldExtractor {
    pub fn new() -> Self {
        Self {
            bindings: Vec::new(),
            seen: Vec::new(),
            err: None,
        }
    }

    fn record_old(&mut self, expr: syn::Expr, span: Span) -> syn::Ident {
        // Reject nested `old(old(...))`.
        let mut nested = OldForbidChecker { err: None };
        nested.visit_expr(&expr);
        if nested.err.is_some() {
            self.err = Some(syn::Error::new(
                span,
                "nested `old(old(...))` is not allowed",
            ));
        }
        if let Some(ret_span) = find_bare_ident(&expr, "ret") {
            self.err = Some(syn::Error::new(
                ret_span,
                "`old(ret)` is invalid because `ret` does not exist before body execution",
            ));
        }
        if let Some(mut_span) = find_mut_ref(&expr) {
            self.err = Some(syn::Error::new(
                mut_span,
                "`old(...)` cannot take a mutable reference (`&mut`)",
            ));
        }
        let key = quote!(#expr).to_string();
        if let Some((_, existing)) = self.seen.iter().find(|(k, _)| *k == key) {
            return existing.clone();
        }
        let ident = syn::Ident::new(&format!("__rattle_old_{}", self.bindings.len()), span);
        self.bindings.push(OldBinding {
            ident: ident.clone(),
            expr,
        });
        self.seen.push((key, ident.clone()));
        ident
    }
}

impl VisitMut for OldExtractor {
    fn visit_expr_mut(&mut self, node: &mut syn::Expr) {
        if self.err.is_some() {
            return;
        }
        if let syn::Expr::Call(call) = node {
            if is_bare_old_ident(&call.func) {
                if call.args.len() != 1 {
                    self.err = Some(syn::Error::new_spanned(
                        call,
                        "`old(...)` expects exactly one expression argument",
                    ));
                    return;
                }
                let arg = call.args[0].clone();
                let span = call.func.span();
                let ident = self.record_old(arg, span);
                *node = syn::parse_quote!(#ident);
                return;
            }
        }
        visit_mut::visit_expr_mut(self, node);
    }
}

struct OldForbidChecker {
    err: Option<syn::Error>,
}

impl syn::visit::Visit<'_> for OldForbidChecker {
    fn visit_expr_call(&mut self, node: &syn::ExprCall) {
        if self.err.is_some() {
            return;
        }
        if is_bare_old_ident(&node.func) {
            self.err = Some(syn::Error::new_spanned(
                node,
                "`old(...)` is only allowed inside `#[ensures(...)]`",
            ));
            return;
        }
        syn::visit::visit_expr_call(self, node);
    }
}

fn is_bare_old_ident(expr: &syn::Expr) -> bool {
    matches!(
        expr,
        syn::Expr::Path(p)
            if p.qself.is_none()
                && p.path.segments.len() == 1
                && p.path.segments[0].ident == "old"
    )
}

/// Returns the span of the first bare identifier matching `target` (excluding `.field` access).
pub fn find_bare_ident(expr: &syn::Expr, target: &str) -> Option<Span> {
    struct IdentFinder<'a> {
        target: &'a str,
        found: Option<Span>,
    }
    impl<'ast> Visit<'ast> for IdentFinder<'_> {
        fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
            if self.found.is_none()
                && node.qself.is_none()
                && node.path.segments.len() == 1
                && node.path.segments[0].ident == self.target
            {
                self.found = Some(node.path.segments[0].ident.span());
            }
        }
        fn visit_expr_field(&mut self, node: &'ast syn::ExprField) {
            // Only visit the receiver base, NOT the field member name.
            self.visit_expr(&node.base);
        }
    }
    let mut f = IdentFinder {
        target,
        found: None,
    };
    f.visit_expr(expr);
    f.found
}

fn find_mut_ref(expr: &syn::Expr) -> Option<Span> {
    struct MutFinder(Option<Span>);
    impl<'ast> Visit<'ast> for MutFinder {
        fn visit_expr_reference(&mut self, node: &'ast syn::ExprReference) {
            if self.0.is_none() && node.mutability.is_some() {
                self.0 = Some(node.span());
            }
            syn::visit::visit_expr_reference(self, node);
        }
    }
    let mut f = MutFinder(None);
    f.visit_expr(expr);
    f.0
}

struct CompileTimePurityChecker {
    err: Option<syn::Error>,
}

impl Visit<'_> for CompileTimePurityChecker {
    fn visit_expr_unsafe(&mut self, node: &syn::ExprUnsafe) {
        if self.err.is_none() {
            self.err = Some(syn::Error::new_spanned(
                node.unsafe_token,
                "contract expressions cannot contain `unsafe` blocks",
            ));
        }
    }
    fn visit_expr_assign(&mut self, node: &syn::ExprAssign) {
        if self.err.is_none() {
            self.err = Some(syn::Error::new_spanned(
                node.eq_token,
                "contract expressions must be pure and cannot contain assignment `=`",
            ));
        }
    }
    fn visit_expr_await(&mut self, node: &syn::ExprAwait) {
        if self.err.is_none() {
            self.err = Some(syn::Error::new_spanned(
                node.await_token,
                "contract expressions must be synchronous and cannot use `.await`",
            ));
        }
    }
}

#[allow(dead_code)]
fn _keep_punct_import(_: Punct) {}

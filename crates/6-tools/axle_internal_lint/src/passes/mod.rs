//! The passes, and the two helpers every one of them needs.
//!
//! A pass is handed the whole [`Corpus`] and appends to the [`Report`]. It is
//! deliberately not a per-file callback: several of the shell gates this crate
//! replaces answer a whole-program question — *is every decision subject filed
//! by some pass*, *does one resolver own this verdict* — and a per-file trait
//! would make those the exception rather than the ordinary case. The corpus is
//! walked and parsed once either way, which is where the cost was.

use crate::corpus::Corpus;
use crate::report::{Report, Rule};

pub mod hir_fact_call_in_codegen;
pub mod hir_visit_in_codegen;
pub mod hir_walker_in_codegen;
pub mod inline_symbol_literal;
pub mod kind_match_outside_dispatcher;
pub mod no_dummy_span;
pub mod no_panic_family;
pub mod no_typeid_zero;
pub mod no_unwrap;
pub mod scope;
pub mod static_fn_self_arg;

/// One invariant, checked over the parsed corpus.
pub trait Pass {
    fn rule(&self) -> Rule;
    fn run(&self, corpus: &Corpus, report: &mut Report);
}

/// Every pass, in report order.
pub fn all() -> Vec<Box<dyn Pass>> {
    vec![
        Box::new(no_unwrap::NoUnwrap),
        Box::new(no_panic_family::NoPanicFamily),
        Box::new(kind_match_outside_dispatcher::KindMatchOutsideDispatcher),
        Box::new(hir_visit_in_codegen::HirVisitInCodegen),
        Box::new(hir_walker_in_codegen::HirWalkerInCodegen),
        Box::new(hir_fact_call_in_codegen::HirFactCallInCodegen),
        Box::new(inline_symbol_literal::InlineSymbolLiteral),
        Box::new(no_dummy_span::NoDummySpan),
        Box::new(no_typeid_zero::NoTypeIdZero),
        Box::new(static_fn_self_arg::StaticFnSelfArg),
    ]
}

/// `true` when these attributes gate the item out of a non-test build.
///
/// Matches `#[cfg(test)]` and the `#[test]` / `#[cfg(all(test, …))]` shapes
/// around it. Asked of an *item*, so a whole module disappears with it and a
/// production item written after that module does not — the distinction a line
/// scanner has to reconstruct from markers and gets wrong in the direction of
/// hiding production code.
pub fn is_test_gated(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        if a.path().is_ident("test") || a.path().is_ident("bench") {
            return true;
        }
        if !a.path().is_ident("cfg") {
            return false;
        }
        // `cfg(test)`, `cfg(all(test, …))`, `cfg(any(test, …))` — the token
        // stream is read rather than parsed into a predicate tree because the
        // question is only whether `test` appears as a bare flag in it, and
        // every spelling that gates on it contains one.
        a.meta
            .require_list()
            .map(|l| {
                l.tokens
                    .clone()
                    .into_iter()
                    .any(|t| matches!(&t, proc_macro2::TokenTree::Ident(i) if i == "test"))
                    || l.tokens.to_string().contains("test")
            })
            .unwrap_or(false)
    })
}

/// The 1-based source line a span starts on.
///
/// `proc-macro2`'s `span-locations` feature is what makes this answer anything
/// but zero; the manifest enables it and says why.
pub fn line_of(span: proc_macro2::Span) -> usize {
    span.start().line
}

pub fn item_is_test_gated(item: &syn::Item) -> bool {
    match item {
        syn::Item::Mod(m) => is_test_gated(&m.attrs),
        syn::Item::Fn(f) => is_test_gated(&f.attrs),
        syn::Item::Impl(i) => is_test_gated(&i.attrs),
        syn::Item::Const(c) => is_test_gated(&c.attrs),
        syn::Item::Static(s) => is_test_gated(&s.attrs),
        syn::Item::Struct(s) => is_test_gated(&s.attrs),
        syn::Item::Enum(e) => is_test_gated(&e.attrs),
        syn::Item::Trait(t) => is_test_gated(&t.attrs),
        syn::Item::Use(u) => is_test_gated(&u.attrs),
        _ => false,
    }
}

pub fn impl_item_is_test_gated(item: &syn::ImplItem) -> bool {
    match item {
        syn::ImplItem::Fn(f) => is_test_gated(&f.attrs),
        syn::ImplItem::Const(c) => is_test_gated(&c.attrs),
        _ => false,
    }
}

/// `true` when a call's callee path ends in the given segments.
///
/// `Span::dummy()`, `axle_diagnostics::Span::dummy()` and a `use`-shortened
/// `dummy()` off an imported `Span` are the same construction; matching the
/// tail is what makes the qualification a spelling rather than a hole.
pub fn call_path_ends_with(call: &syn::ExprCall, tail: &[&str]) -> bool {
    let syn::Expr::Path(p) = &*call.func else {
        return false;
    };
    let segs = &p.path.segments;
    if segs.len() < tail.len() {
        return false;
    }
    segs.iter()
        .skip(segs.len() - tail.len())
        .zip(tail)
        .all(|(s, want)| s.ident == *want)
}

/// `true` when an expression is exactly the given integer literal.
pub fn is_int_literal(expr: &syn::Expr, want: u64) -> bool {
    let syn::Expr::Lit(l) = expr else {
        return false;
    };
    let syn::Lit::Int(i) = &l.lit else {
        return false;
    };
    i.base10_parse::<u64>().is_ok_and(|v| v == want)
}

/// A walk that reports every free call a predicate accepts, skipping test items.
///
/// Several rules are "this construction does not belong here" and differ only
/// in which construction. Sharing the traversal keeps the test-gating decision
/// in one place rather than re-derived per rule.
pub struct CallWalk<F> {
    accept: F,
    pub out: Vec<(usize, String)>,
}

impl<F: FnMut(&syn::ExprCall) -> Option<String>> CallWalk<F> {
    pub fn new(accept: F) -> Self {
        Self {
            accept,
            out: Vec::new(),
        }
    }
}

impl<'ast, F: FnMut(&syn::ExprCall) -> Option<String>> syn::visit::Visit<'ast> for CallWalk<F> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_impl_item(self, item);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Some(found) = (self.accept)(call) {
            let line = match &*call.func {
                syn::Expr::Path(p) => p
                    .path
                    .segments
                    .last()
                    .map(|s| line_of(s.ident.span()))
                    .unwrap_or(0),
                _ => 0,
            };
            self.out.push((line, found));
        }
        syn::visit::visit_expr_call(self, call);
    }
}

//! CONV-021 — no `.unwrap()` in production code.
//!
//! `.unwrap()` is an undocumented panic site. The convention asks for `?`, an
//! `.unwrap_or*`, or an `.expect("<invariant>")` whose message states what
//! makes the `None` unreachable.
//!
//! # What the syntax tree buys over the grep
//!
//! The shell gate matched the text `.unwrap()` and then subtracted lines that
//! *begin* with `//`. Two shapes survive that subtraction and are not calls:
//!
//!   * a string literal — `"replace .unwrap() with ?"`, which is how the
//!     repository's own diagnostic advice was reported as a violation;
//!   * a doc comment's fenced example, or any comment that follows code on the
//!     same line.
//!
//! A false positive is the worse direction for a gate's survival: a rule that
//! reports correct code is a rule somebody appends `|| true` to. Here the
//! question is "is this a method call named `unwrap` taking no arguments",
//! which a comment and a string literal are not, at any spelling.
//!
//! The exclusion of test code is structural for the same reason: `#[cfg(test)]`
//! is an attribute on an item, so what it guards is never visited, and a
//! production item written below such a module still is.

use syn::visit::Visit;

use super::{is_test_gated, line_of, Pass};
use crate::corpus::{Corpus, SourceFile};
use crate::report::{Finding, Report, Rule};

pub struct NoUnwrap;

impl Pass for NoUnwrap {
    fn rule(&self) -> Rule {
        Rule::NoUnwrap
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            let mut v = Walk {
                file,
                out: Vec::new(),
            };
            v.visit_file(&file.ast);
            for line in v.out {
                report.push(Finding {
                    rule: Rule::NoUnwrap,
                    file: file.path.clone(),
                    line,
                    found: ".unwrap()".to_string(),
                    remedy: "propagate with `?`, answer with `.unwrap_or*`, or state the \
                             invariant in `.expect(\"…\")`"
                        .to_string(),
                });
            }
        }
    }
}

struct Walk<'a> {
    file: &'a SourceFile,
    out: Vec<usize>,
}

impl<'ast> Visit<'ast> for Walk<'_> {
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

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        // `.unwrap()` and nothing else: `.unwrap_or(…)` is a different name,
        // and an `unwrap` taking arguments is somebody's own method.
        if call.method == "unwrap" && call.args.is_empty() {
            self.out.push(line_of(call.method.span()));
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

impl Walk<'_> {
    /// Kept so a future pass can report which crate a finding came from
    /// without re-deriving it from the path at the call site.
    #[allow(dead_code)]
    fn crate_name(&self) -> Option<&str> {
        self.file.crate_name()
    }
}

fn item_is_test_gated(item: &syn::Item) -> bool {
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

fn impl_item_is_test_gated(item: &syn::ImplItem) -> bool {
    match item {
        syn::ImplItem::Fn(f) => is_test_gated(&f.attrs),
        syn::ImplItem::Const(c) => is_test_gated(&c.attrs),
        _ => false,
    }
}

//! CONV-021 — no `.unwrap()` in production code.
//!
//! `.unwrap()` is an undocumented panic site. The convention asks for `?`, an
//! `.unwrap_or*`, or an `.expect("<invariant>")` whose message states what
//! makes the `None` unreachable.
//!
//! # A call, not the characters that spell one
//!
//! Two shapes hold the text `.unwrap()` and are not calls: a string literal —
//! this repository's own advice about the rule, `"replace .unwrap() with ?"`,
//! is one — and a comment, including a doc example and one written after code
//! on the same line. A false positive is the worse direction for a rule's
//! survival, because a rule that reports correct code is a rule somebody
//! silences.
//!
//! The question here is whether this is a method call named `unwrap` taking no
//! arguments, which neither a comment nor a string literal is, at any
//! spelling.
//!
//! The exclusion of test code is structural for the same reason: `#[cfg(test)]`
//! is an attribute on an item, so what it guards is never visited, and a
//! production item written below such a module still is.

use syn::visit::Visit;

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct NoUnwrap;

impl Pass for NoUnwrap {
    fn rule(&self) -> Rule {
        Rule::NoUnwrap
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            let mut v = Walk { out: Vec::new() };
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

struct Walk {
    out: Vec<usize>,
}

impl<'ast> Visit<'ast> for Walk {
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

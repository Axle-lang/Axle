//! CONV-012 — a static call never gets a synthetic `self` prepended.
//!
//! An Axle class method with no receiver is dispatched as a plain function
//! with exactly the user's arguments. Inserting a `SelfExpr` at position zero
//! builds a call with one argument more than the LLVM signature expects, which
//! surfaces as an assertion or an ABI mismatch rather than as a diagnostic.
//!
//! Asked of the call: an `insert` at index zero whose value mentions
//! `SelfExpr`. The text form had to match the two orderings of the same line
//! as alternatives, because a regex reads left to right and the argument may
//! be built inline or bound first.

use syn::visit::{self, Visit};

use super::{impl_item_is_test_gated, is_int_literal, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// Where the dispatch decision is made.
const CRATE: &str = "axle_sema_lowering";

pub struct StaticFnSelfArg;

impl Pass for StaticFnSelfArg {
    fn rule(&self) -> Rule {
        Rule::StaticFnSelfArg
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name() != Some(CRATE) {
                continue;
            }
            let mut w = Walk { out: Vec::new() };
            w.visit_file(&file.ast);
            for line in w.out {
                report.push(Finding {
                    rule: Rule::StaticFnSelfArg,
                    file: file.path.clone(),
                    line,
                    found: "args.insert(0, … SelfExpr …)".to_string(),
                    remedy: "dispatch the static through `HirCallTarget::Function(fid)` with \
                             the user's arguments and no receiver"
                        .to_string(),
                });
            }
        }
    }
}

struct Walk {
    out: Vec<usize>,
}

/// `true` when the token stream of this expression names `SelfExpr`.
///
/// Read off the expression rather than its text: the value may be a call, a
/// path, or a struct literal, and all three are the same insertion.
fn mentions_self_expr(expr: &syn::Expr) -> bool {
    use quote_free::mentions;
    mentions(expr, "SelfExpr")
}

mod quote_free {
    use syn::visit::Visit;

    struct Find<'a> {
        needle: &'a str,
        found: bool,
    }

    impl<'ast> Visit<'ast> for Find<'_> {
        fn visit_ident(&mut self, i: &'ast proc_macro2::Ident) {
            if i == self.needle {
                self.found = true;
            }
        }
    }

    /// `true` when any identifier inside `expr` is `needle`.
    pub fn mentions(expr: &syn::Expr, needle: &str) -> bool {
        let mut f = Find {
            needle,
            found: false,
        };
        f.visit_expr(expr);
        f.found
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        visit::visit_impl_item(self, item);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "insert"
            && call.args.len() == 2
            && is_int_literal(&call.args[0], 0)
            && mentions_self_expr(&call.args[1])
        {
            self.out.push(line_of(call.method.span()));
        }
        visit::visit_expr_method_call(self, call);
    }
}

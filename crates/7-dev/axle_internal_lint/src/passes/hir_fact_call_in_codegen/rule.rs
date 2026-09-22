//! The verdict: which `axle_hir` names a codegen call site may not spell, and
//! which L0 bodies hold one out of the call graph.
//!
//! Entry: the corpus. Exit: findings appended, never an early return that hides
//! a shape the rule could not read.

use std::collections::BTreeSet;

use syn::visit::{self, Visit};
use syn::Expr;

use crate::corpus::Corpus;
use crate::passes::hir_fact_call_in_codegen::declarations::{collect_declarations, Declaration};
use crate::passes::hir_fact_call_in_codegen::reach::{reach, Reach};
use crate::passes::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::report::{Finding, Report, Rule};

const CODEGEN_CRATE: &str = "axle_codegen";

pub struct HirFactCallInCodegen;

impl Pass for HirFactCallInCodegen {
    fn rule(&self) -> Rule {
        Rule::HirFactCallInCodegen
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let declarations = collect_declarations(corpus);
        let reach = reach(&declarations);
        if reach.reached.is_empty() {
            return;
        }

        report_held_helpers(&declarations, &reach, report);
        if reach.forbidden.is_empty() {
            return;
        }

        for file in corpus.production() {
            if file.crate_name() != Some(CODEGEN_CRATE) {
                continue;
            }
            let mut v = Walk {
                names: &reach.forbidden,
                out: Vec::new(),
            };
            v.visit_file(&file.ast);
            for (line, name) in v.out {
                report.push(Finding {
                    rule: Rule::HirFactCallInCodegen,
                    file: file.path.clone(),
                    line,
                    found: format!("{name}(... &HirExpr ...)"),
                    remedy: "hosting the helper in L0 does not make the call legal - stamp \
                             the verdict on the node in the pass that builds it and read \
                             the field here"
                        .to_string(),
                });
            }
        }
    }
}

/// Report every held derivation, where it is held.
///
/// The closure follows calls; a name bound, returned or stored leaves it, and
/// the callee that later reads it is a name the syntax does not give. Refusing
/// there is the only sound answer, and it is cheap: holding a fact helper as a
/// value is a deliberate shape, not one a body drifts into.
fn report_held_helpers(declarations: &[Declaration], reach: &Reach, report: &mut Report) {
    for d in declarations {
        for (name, line) in &d.held {
            if !reach.reached.contains(name) {
                continue;
            }
            report.push(Finding {
                rule: Rule::HirFactCallInCodegen,
                file: d.file.clone(),
                line: *line,
                found: format!("{name} held as a value"),
                remedy: "call the helper where the verdict is wanted, or read the stamp it \
                         derives - holding it puts the derivation beyond the call graph, \
                         where codegen reaches it through a name this rule cannot follow"
                    .to_string(),
            });
        }
    }
}

/// The ban, read at codegen's call sites.
struct Walk<'a> {
    names: &'a BTreeSet<String>,
    out: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for Walk<'_> {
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

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(p) = &*call.func {
            if let Some(last) = p.path.segments.last() {
                let name = last.ident.to_string();
                if self.names.contains(&name) {
                    self.out.push((line_of(last.ident.span()), name));
                }
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if self.names.contains(&name) {
            self.out.push((line_of(call.method.span()), name));
        }
        visit::visit_expr_method_call(self, call);
    }
}

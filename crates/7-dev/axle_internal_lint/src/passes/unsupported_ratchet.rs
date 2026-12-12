//! The count of `Unsupported` sites in codegen, held to a baseline.
//!
//! A `CodegenError::Unsupported` is the back end saying a construct reached it
//! that it cannot emit — which means sema let it through. The user sees a
//! message from the wrong phase, with no span and no `E0xxx`, for a program the
//! type checker should have refused. Each one is a transitional site, and the
//! count is debt.
//!
//! # A ratchet, not a ceiling
//!
//! It fails in **both** directions, and the second is the one that matters. A
//! baseline above the real count is room for a removed site to come back with
//! nothing going red — the debt is then paid and unpaid at the same time, and
//! only the number says which. So a site removed without the baseline following
//! is reported as loudly as a site added.
//!
//! # A call, not the characters that spell one
//!
//! The text `unsupported(` is in this module's own prose and in the remedy a
//! report prints, and is split from its arguments when rustfmt breaks a call
//! after the receiver. So the question is a call to a function named
//! `unsupported`, or a construction of the `Unsupported` variant — two shapes,
//! asked of the tree.
//!
//! `error/` is not counted: that is where the variant and its factory are
//! *defined*, and a definition is not a site.

use syn::visit::{self, Visit};

use super::scope::{Scope, CODEGEN};
use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct UnsupportedRatchet;

const SCOPE: Scope = CODEGEN;

/// The debt as it stands. Lower it in the commit that removes a site.
pub const BASELINE: usize = 3;

/// Where the variant and its factory live — definitions, not sites.
const DEFINITION: &str = "axle_codegen_lowering/src/error/";

impl Pass for UnsupportedRatchet {
    fn rule(&self) -> Rule {
        Rule::UnsupportedRatchet
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let mut sites: Vec<(std::path::PathBuf, usize)> = Vec::new();
        for file in corpus.production() {
            if !SCOPE.covers(file) {
                continue;
            }
            if file
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .contains(DEFINITION)
            {
                continue;
            }
            let mut v = Walk { out: Vec::new() };
            v.visit_file(&file.ast);
            sites.extend(v.out.into_iter().map(|line| (file.path.clone(), line)));
        }

        if sites.len() == BASELINE {
            return;
        }
        let (verdict, remedy) = if sites.len() > BASELINE {
            (
                "above",
                "sema should refuse the construct with a spanned `E0xxx` \
                 (`hir_builder::checks::unsupported_features`) rather than letting it \
                 reach a phase with no span to report at. A deliberate transitional \
                 site raises BASELINE in this pass, in the commit that adds it"
                    .to_string(),
            )
        } else {
            (
                "below",
                format!(
                    "the debt shrank and the ratchet did not follow: lower BASELINE to \
                     {} in the commit that removed the site. A baseline above the real \
                     count is room for a removed site to return with nothing going red",
                    sites.len()
                ),
            )
        };
        // One finding, not one per site: the subject is the count, and a report
        // naming every site would bury the number that is the verdict.
        report.push(Finding {
            rule: Rule::UnsupportedRatchet,
            file: sites
                .first()
                .map_or_else(|| DEFINITION.into(), |(p, _)| p.clone()),
            line: sites.first().map_or(0, |(_, l)| *l),
            found: format!(
                "{} `Unsupported` site(s), {verdict} the baseline of {BASELINE}",
                sites.len()
            ),
            remedy,
        });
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
        visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        visit::visit_impl_item(self, item);
    }

    /// `unsupported(…)` — the factory, however it is pathed.
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*call.func {
            if let Some(last) = p.path.segments.last() {
                if last.ident == "unsupported" {
                    self.out.push(line_of(last.ident.span()));
                }
            }
        }
        visit::visit_expr_call(self, call);
    }

    /// `CodegenError::Unsupported { … }` — the variant built at the site.
    fn visit_expr_struct(&mut self, lit: &'ast syn::ExprStruct) {
        if let Some(last) = lit.path.segments.last() {
            if last.ident == "Unsupported" {
                self.out.push(line_of(last.ident.span()));
            }
        }
        visit::visit_expr_struct(self, lit);
    }
}

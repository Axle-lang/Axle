//! CONV-001 / CONV-028 — `axle_codegen` neither imports nor implements the
//! HIR visitors.
//!
//! Codegen does not walk the HIR for analysis. Every cross-cutting fact it
//! needs is a field a sema pass stamped, and a `HirVisit` implementation here
//! is codegen re-deriving what sema already decided — the drift that ends in a
//! binary which stops honouring the verified semantics, with no diagnostic.
//!
//! # Every spelling of one declaration
//!
//! A visitor arrives under several shapes: an import indented inside a module
//! or a function body, a grouped `use axle_hir::{visitor::HirVisit, HirType};`,
//! an `impl<'a> HirVisit<'a> for X` whose generics start the line once it
//! wraps. Anchoring on a line's first characters admits some and not others.
//! The import tree is walked instead, and the impl's trait path is read, so all
//! of them are one case.

use syn::visit::Visit;

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

const CRATE: &str = "axle_codegen";

/// The traits a walker is written against.
const VISITORS: [&str; 2] = ["HirVisit", "HirVisitMut"];

pub struct HirVisitInCodegen;

impl Pass for HirVisitInCodegen {
    fn rule(&self) -> Rule {
        Rule::HirVisitInCodegen
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name() != Some(CRATE) {
                continue;
            }
            let mut v = Walk { out: Vec::new() };
            v.visit_file(&file.ast);
            for (line, found) in v.out {
                report.push(Finding {
                    rule: Rule::HirVisitInCodegen,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "stamp the fact on the HIR node in the sema pass that proves \
                             it, and read the field at lowering time"
                        .to_string(),
                });
            }
        }
    }
}

struct Walk {
    out: Vec<(usize, String)>,
}

/// Every name a `use` tree brings in, so a grouped or renamed import is read
/// the same as a plain one.
fn use_tree_names(tree: &syn::UseTree, out: &mut Vec<(String, proc_macro2::Span)>) {
    match tree {
        syn::UseTree::Path(p) => use_tree_names(&p.tree, out),
        syn::UseTree::Name(n) => out.push((n.ident.to_string(), n.ident.span())),
        syn::UseTree::Rename(r) => out.push((r.ident.to_string(), r.ident.span())),
        syn::UseTree::Group(g) => {
            for t in &g.items {
                use_tree_names(t, out);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        match item {
            syn::Item::Use(u) => {
                let mut names = Vec::new();
                use_tree_names(&u.tree, &mut names);
                for (name, span) in names {
                    if VISITORS.contains(&name.as_str()) {
                        self.out.push((line_of(span), format!("use … {name}")));
                    }
                }
            }
            syn::Item::Impl(i) => {
                if let Some((path, _)) = &i.trait_ {
                    if let Some(last) = path.segments.last() {
                        let name = last.ident.to_string();
                        if VISITORS.contains(&name.as_str()) {
                            self.out
                                .push((line_of(last.ident.span()), format!("impl {name}")));
                        }
                    }
                }
            }
            _ => {}
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_impl_item(self, item);
    }
}

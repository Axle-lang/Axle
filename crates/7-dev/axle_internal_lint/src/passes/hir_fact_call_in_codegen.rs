//! CONV-001, read at the **call** - no codegen call to an `axle_hir` helper
//! that derives a fact from an `&HirExpr`.
//!
//! The sibling rules ask where a helper is *declared*: no visitor implemented
//! in codegen, no fact-returning signature written there. A helper hosted in
//! `axle_hir` passes both and is still codegen deriving a fact from HIR shape
//! at the moment codegen calls it. `PointerNullability::of_operand(inner)` was
//! exactly that - a `fn(&HirExpr) -> verdict` in L0, called from
//! `alloc/transitions.rs`, deciding whether a refcount decrement kept its null
//! guard. Two answers to one question, one of them taken at emission.
//!
//! The forbidden names are **derived, never carried**. A hand-kept list is the
//! same failure one level up: the day a new fact helper lands in `axle_hir`, a
//! list would not know, and the rule would report OK over the very drift it
//! exists to catch.
//!
//! A method with an `&self` receiver in an `impl HirExpr` block is collected
//! too: the receiver *is* the `&HirExpr` parameter, spelled so that a
//! signature scan reading only the typed arguments never sees it.
//! `HirExpr::reinterprets_bytes` was exactly that - a walk down the addressing
//! chain, called from codegen to decide whether an access carried an alias tag.
//!
//! A helper taking `&HirType` is deliberately not collected - a type is data
//! codegen must read to choose its LLVM types. That is the line CONV-001
//! draws, and it is drawn on the parameter.
//!
//! # What the tree sees that the text did not
//!
//! The scanner looked for the name followed by an opening parenthesis. That
//! matches the declaration of a same-named local helper, a method of the same
//! name on an unrelated type, the name inside a comment, and the name inside a
//! string. Here a finding is a *call expression* whose callee ends in the name.

use std::collections::BTreeSet;

use syn::visit::{self, Visit};
use syn::{Expr, FnArg, ImplItem, Item, ReceiverKind, Type, Visibility};

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

const HIR_CRATE: &str = "axle_hir";
const CODEGEN_CRATE: &str = "axle_codegen";

pub struct HirFactCallInCodegen;

impl Pass for HirFactCallInCodegen {
    fn rule(&self) -> Rule {
        Rule::HirFactCallInCodegen
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        // Collected first, from `axle_hir` itself: every public helper whose
        // signature takes an `&HirExpr`.
        let mut shape_fns: BTreeSet<String> = BTreeSet::new();
        for file in corpus.production() {
            if file.crate_name() != Some(HIR_CRATE) {
                continue;
            }
            collect_shape_fns(&file.ast, &mut shape_fns);
        }
        if shape_fns.is_empty() {
            return;
        }

        for file in corpus.production() {
            if file.crate_name() != Some(CODEGEN_CRATE) {
                continue;
            }
            let mut v = Walk {
                names: &shape_fns,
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

/// Every `pub fn` in this file whose parameters include a reference to an
/// `HirExpr`, at any path spelling and through any lifetime — the `&self` of
/// an `impl HirExpr` method included.
fn collect_shape_fns(file: &syn::File, out: &mut BTreeSet<String>) {
    walk_items(&file.items, out);
}

fn walk_items(items: &[syn::Item], out: &mut BTreeSet<String>) {
    for item in items {
        if item_is_test_gated(item) {
            continue;
        }
        match item {
            Item::Fn(f) => {
                if matches!(f.vis, Visibility::Public(_)) && takes_hir_expr(&f.sig) {
                    out.insert(f.sig.ident.to_string());
                }
            }
            Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    walk_items(inner, out);
                }
            }
            Item::Impl(i) => {
                let on_hir_expr = names_hir_expr(&i.self_ty);
                for it in &i.items {
                    if let ImplItem::Fn(f) = it {
                        let asks_the_node =
                            takes_hir_expr(&f.sig) || (on_hir_expr && borrows_self(&f.sig));
                        if matches!(f.vis, Visibility::Public(_)) && asks_the_node {
                            out.insert(f.sig.ident.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn takes_hir_expr(sig: &syn::Signature) -> bool {
    sig.inputs.iter().any(|a| match a {
        FnArg::Typed(t) => references_hir_expr(&t.ty),
        FnArg::Receiver(_) => false,
    })
}

fn references_hir_expr(ty: &syn::Type) -> bool {
    match ty {
        Type::Reference(r) => match &*r.elem {
            Type::Path(_) => names_hir_expr(&r.elem),
            other => references_hir_expr(other),
        },
        _ => false,
    }
}

/// Whether `ty` is the `HirExpr` path itself, at any spelling.
fn names_hir_expr(ty: &syn::Type) -> bool {
    match ty {
        Type::Path(p) => p.path.segments.last().is_some_and(|s| s.ident == "HirExpr"),
        _ => false,
    }
}

/// Whether the method takes its receiver by reference (`&self` / `&mut self`).
fn borrows_self(sig: &syn::Signature) -> bool {
    sig.inputs.iter().any(|a| match a {
        FnArg::Receiver(r) => matches!(r.kind, ReceiverKind::Reference(..)),
        FnArg::Typed(_) => false,
    })
}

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

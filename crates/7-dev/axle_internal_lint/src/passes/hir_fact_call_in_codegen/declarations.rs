//! What `axle_hir`'s declarations say: which of them ask the node, and what the
//! names in each body are.
//!
//! Entry: [`collect_declarations`]. Exit: one [`Declaration`] per `fn` and per
//! `impl` method of the crate, test-gated items left out, each carrying its
//! body's names read the two ways the closure needs them.
//!
//! Nothing here decides anything about codegen. This module answers what L0
//! *is*; the rule decides what follows from it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};
use syn::visit::{self, Visit};
use syn::{Expr, FnArg, ImplItem, Item, ReceiverKind, Type, Visibility};

use crate::corpus::Corpus;
use crate::passes::{impl_item_is_test_gated, item_is_test_gated, line_of};

const HIR_CRATE: &str = "axle_hir";

/// One `fn` declared in `axle_hir`: what it asks the HIR, and what its body
/// does with the names in it.
pub(crate) struct Declaration {
    pub(crate) name: String,
    /// The file it is declared in, so a finding can point at the declaration
    /// rather than at codegen.
    pub(crate) file: PathBuf,
    /// A parameter or the receiver is an `&HirExpr` - where the fact is
    /// computed, as opposed to handed out.
    pub(crate) asks_the_node: bool,
    /// `pub`, so codegen could spell this call: the only half of the closure
    /// that can become a finding.
    pub(crate) reachable: bool,
    /// Every name called in the body, however it is spelled. A derivation
    /// reached through one of these is reached.
    pub(crate) called: BTreeSet<String>,
    /// Every name the body holds rather than calls, with the line it does it
    /// on. A derivation reached through one of these is out of reach.
    pub(crate) held: BTreeMap<String, usize>,
}

pub(crate) fn collect_declarations(corpus: &Corpus) -> Vec<Declaration> {
    let mut out = Vec::new();
    for file in corpus.production() {
        if file.crate_name() != Some(HIR_CRATE) {
            continue;
        }
        collect_items(&file.ast.items, &file.path, &mut out);
    }
    out
}

fn collect_items(items: &[syn::Item], file: &Path, out: &mut Vec<Declaration>) {
    for item in items {
        if item_is_test_gated(item) {
            continue;
        }
        match item {
            Item::Fn(f) => {
                let names = body_names(&f.block);
                out.push(Declaration {
                    name: f.sig.ident.to_string(),
                    file: file.to_path_buf(),
                    asks_the_node: takes_hir_expr(&f.sig),
                    reachable: matches!(f.vis, Visibility::Public(_)),
                    called: names.called,
                    held: names.held,
                });
            }
            Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    collect_items(inner, file, out);
                }
            }
            Item::Impl(i) => {
                let on_hir_expr = names_hir_expr(&i.self_ty);
                for it in &i.items {
                    if impl_item_is_test_gated(it) {
                        continue;
                    }
                    let ImplItem::Fn(f) = it else { continue };
                    let names = body_names(&f.block);
                    out.push(Declaration {
                        name: f.sig.ident.to_string(),
                        file: file.to_path_buf(),
                        asks_the_node: takes_hir_expr(&f.sig)
                            || (on_hir_expr && borrows_self(&f.sig)),
                        reachable: matches!(f.vis, Visibility::Public(_)),
                        called: names.called,
                        held: names.held,
                    });
                }
            }
            _ => {}
        }
    }
}

/// What one body says about the names in it.
struct BodyNames {
    called: BTreeSet<String>,
    held: BTreeMap<String, usize>,
}

/// Read a body in the two ways a name can appear in one.
///
/// A name is either **called**, in which case a derivation flows through it and
/// the closure follows, or **held** - bound, returned, stored in a field - in
/// which case the derivation leaves the call graph and nothing below can follow
/// it. A method's receiver and a call's argument are read as calls; `value`
/// carries the reason.
fn body_names(block: &syn::Block) -> BodyNames {
    struct Names {
        called: BTreeSet<String>,
        held: BTreeMap<String, usize>,
    }

    impl<'ast> Visit<'ast> for Names {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            match &*call.func {
                Expr::Path(p) => self.callee(&p.path),
                // A callee the syntax does not name - `(f)(x)`, a field holding
                // the `fn` - is a value: nothing here can say which declaration
                // it calls, and the expression reading it is holding it.
                other => self.visit_expr(other),
            }
            // The callee is not descended into, or a call would also read as
            // holding the name it calls.
            for arg in &call.args {
                self.value(arg);
            }
        }

        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            self.called.insert(call.method.to_string());
            self.value(&call.receiver);
            for arg in &call.args {
                self.value(arg);
            }
        }

        fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
            if let Some(last) = path.path.segments.last() {
                self.held
                    .entry(last.ident.to_string())
                    .or_insert_with(|| line_of(last.ident.span()));
            }
            visit::visit_expr_path(self, path);
        }

        fn visit_macro(&mut self, mac: &'ast syn::Macro) {
            macro_idents(mac.tokens.clone(), &mut self.called);
        }
    }

    impl<'ast> Names {
        fn callee(&mut self, path: &syn::Path) {
            if let Some(last) = path.segments.last() {
                self.called.insert(last.ident.to_string());
            }
        }

        /// A name read as a value by the expression around it: an argument, or a
        /// method's receiver.
        ///
        /// A bare path here is the callee's to invoke rather than the graph's to
        /// follow - `is_some_and(pred)` calls `pred` in the same expression, and
        /// when the callee is a declaration of the crate the edge is found by
        /// the callee's own name - so it reads as a call and never as an escape.
        /// Anything else is descended into: a closure passed along still calls
        /// what its body names.
        fn value(&mut self, e: &'ast syn::Expr) {
            match e {
                Expr::Path(p) => self.callee(&p.path),
                Expr::Reference(r) => self.value(&r.expr),
                Expr::Paren(p) => self.value(&p.expr),
                Expr::Group(g) => self.value(&g.expr),
                other => self.visit_expr(other),
            }
        }
    }

    let mut names = Names {
        called: BTreeSet::new(),
        held: BTreeMap::new(),
    };
    names.visit_block(block);
    BodyNames {
        called: names.called,
        held: names.held,
    }
}

/// Every identifier in a macro's tokens, groups descended into. A macro is raw
/// tokens rather than a call expression, so the identifiers are all a
/// `debug_assert!` or a `matches!` spelling a call leaves behind.
fn macro_idents(tokens: TokenStream, out: &mut BTreeSet<String>) {
    for token in tokens {
        match token {
            TokenTree::Ident(i) => {
                out.insert(i.to_string());
            }
            TokenTree::Group(g) => macro_idents(g.stream(), out),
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

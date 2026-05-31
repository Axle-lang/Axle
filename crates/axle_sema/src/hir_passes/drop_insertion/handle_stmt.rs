//! Per-statement dispatcher for the drop-insertion walker.
//!
//! `handle_stmt` decides what each statement contributes to the
//! cleanup chain : a `VariableDecl` may register an owning binding,
//! a `Return` / `Throw` flushes the current chain (skipping bindings
//! the exit value still reads), control-flow statements recurse into
//! their bodies. Split into its own file because the method is by
//! far the biggest in the walker (one arm per `HirStmtKind` variant).

use super::{collect_locals, is_heap_array, is_returnable_pod, Walker};
use crate::error::SemanticError;
use axle_hir::visitor::walk_stmt_rewrite;
use axle_hir::{HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, HirVariableDecl};
use std::collections::HashSet;

impl Walker<'_> {
    pub(super) fn handle_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                // Track every binding whose type carries a heap
                // allocation we own. The emit-site looks the type
                // back up to pick the right cleanup shape
                // (`RefcountDec` / `FreeArray` / `LibcFree`).
                if let Some(class) = self.stack_alloc_class_with_dtor(&decl) {
                    self.stack_dtor_classes.insert(decl.local, class);
                    match self.scopes.last_mut() {
                        Some(scope) => scope.push(decl.local),
                        None => self
                            .errors
                            .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span)),
                    }
                    out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                    return;
                }
                if matches!(decl.ty, HirType::HeapShared(_)) || is_heap_array(&decl.ty) {
                    // Origin collapse only applies to single-owner
                    // backings : a `T[]` libc buffer is freed once
                    // regardless of how many local names reach it,
                    // so aliasing must not multiply the `free`. A
                    // `Shared<T>` binding is the opposite — each
                    // alias is a distinct refcount slot tracked by
                    // `transforms::refcount_balance`, so every
                    // alias keeps its own scope-exit dec.
                    let collapse_eligible = is_heap_array(&decl.ty);
                    let origin = if collapse_eligible {
                        decl.init
                            .as_ref()
                            .and_then(|init| self.origins.resolve(init))
                    } else {
                        None
                    };
                    let is_alias = matches!(origin, Some(o) if self.owned_origins.contains(&o));
                    if !is_alias {
                        if let Some(o) = origin {
                            self.owned_origins.insert(o);
                        }
                        match self.scopes.last_mut() {
                            Some(scope) => scope.push(decl.local),
                            None => self
                                .errors
                                .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span)),
                        }
                    }
                }
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            }
            HirStmtKind::Return(expr) => {
                // `return buf.length;` reads `buf` but only the POD
                // length escapes — the buffer must still be freed. The
                // conservative skip set (every read local) would leak it.
                // When the return value is a self-contained scalar that
                // reads an owning binding, hoist it into a temp computed
                // *before* the frees, then free every owning binding (a
                // POD copy can't alias freed storage), then return the
                // temp. Other shapes keep the read-skip path: a read that
                // truly escapes (the binding itself, or an owning
                // projection) must outlive the cleanup.
                match expr {
                    Some(e) if is_returnable_pod(&e.ty) && self.reads_owning_binding(&e) => {
                        let ty = e.ty.clone();
                        let tmp = self.fresh_local(ty.clone(), span);
                        out.push(HirStmt::new(
                            HirStmtKind::VariableDecl(HirVariableDecl {
                                local: tmp,
                                name: format!("__ret{}", tmp.0),
                                ty: ty.clone(),
                                init: Some(e),
                                mutability: axle_common::Mutability::Mutable,
                            }),
                            span,
                        ));
                        self.emit_exit_decs(out, &HashSet::new(), span);
                        let ret = HirExpr::new(self.fresh_id(), span, ty, HirExprKind::Local(tmp));
                        out.push(HirStmt::new(HirStmtKind::Return(Some(ret)), span));
                    }
                    other => {
                        let referenced = other.as_ref().map(collect_locals).unwrap_or_default();
                        self.emit_exit_decs(out, &referenced, span);
                        out.push(HirStmt::new(HirStmtKind::Return(other), span));
                    }
                }
            }
            HirStmtKind::Throw(throw) => {
                let referenced = collect_locals(&throw.value);
                self.emit_exit_decs(out, &referenced, span);
                out.push(HirStmt::new(HirStmtKind::Throw(throw), span));
            }
            HirStmtKind::While(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::While(s), span));
            }
            HirStmtKind::DoWhile(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::DoWhile(s), span));
            }
            HirStmtKind::ForLoop(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForLoop(s), span));
            }
            HirStmtKind::ForOf(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForOf(s), span));
            }
            HirStmtKind::ForIn(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForIn(s), span));
            }
            HirStmtKind::Break => {
                self.emit_loop_exit_decs(out, span);
                out.push(HirStmt::new(HirStmtKind::Break, span));
            }
            HirStmtKind::Continue => {
                self.emit_loop_exit_decs(out, span);
                out.push(HirStmt::new(HirStmtKind::Continue, span));
            }
            // If / Block / TryCatch / Synchronized recurse
            // into their sub-blocks (via the scope-managing
            // `rewrite_block`); TryResources / Defer / leaves re-emit
            // verbatim. Both are the exhaustive default walk — routing
            // them through it means a new `HirStmtKind` forces a
            // decision in `walk_stmt_rewrite` rather than landing in a
            // silent wildcard here.
            other => walk_stmt_rewrite(self, HirStmt::new(other, span), out),
        }
    }
}

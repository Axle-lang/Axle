//! Per-statement dispatcher for the drop-insertion walker.
//!
//! `handle_stmt` decides what each statement contributes to the
//! cleanup chain : a `VariableDecl` may register an owning binding,
//! a `Return` / `Throw` flushes the current chain (skipping bindings
//! the exit value still reads), control-flow statements recurse into
//! their bodies. Split into its own file because the method is by
//! far the biggest in the walker (one arm per `HirStmtKind` variant).

use super::{collect_locals, is_heap_array, Walker};
use crate::error::SemanticError;
use axle_hir::{HirStmt, HirStmtKind, HirType};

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
                let referenced = expr.as_ref().map(collect_locals).unwrap_or_default();
                self.emit_exit_decs(out, &referenced, span);
                out.push(HirStmt::new(HirStmtKind::Return(expr), span));
            }
            HirStmtKind::Throw(throw) => {
                let referenced = collect_locals(&throw.value);
                self.emit_exit_decs(out, &referenced, span);
                out.push(HirStmt::new(HirStmtKind::Throw(throw), span));
            }
            HirStmtKind::If(mut s) => {
                self.walk_block(&mut s.then_block);
                if let Some(b) = s.else_block.as_mut() {
                    self.walk_block(b);
                }
                if let Some(else_if) = s.else_if.as_mut() {
                    let inner =
                        std::mem::replace(else_if.as_mut(), HirStmt::new(HirStmtKind::Error, span));
                    let mut scratch: Vec<HirStmt> = Vec::new();
                    self.handle_stmt(inner, &mut scratch);
                    if let Some(first) = scratch.into_iter().next() {
                        *else_if.as_mut() = first;
                    }
                }
                out.push(HirStmt::new(HirStmtKind::If(s), span));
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
            HirStmtKind::Switch(mut s) => {
                for case in &mut s.cases {
                    self.walk_block(&mut case.body);
                }
                if let Some(b) = s.default.as_mut() {
                    self.walk_block(b);
                }
                out.push(HirStmt::new(HirStmtKind::Switch(s), span));
            }
            HirStmtKind::Block(mut b) => {
                self.walk_block(&mut b);
                out.push(HirStmt::new(HirStmtKind::Block(b), span));
            }
            HirStmtKind::TryCatch(mut s) => {
                self.walk_block(&mut s.try_block);
                for c in &mut s.catches {
                    self.walk_block(&mut c.body);
                }
                out.push(HirStmt::new(HirStmtKind::TryCatch(s), span));
            }
            HirStmtKind::Synchronized(mut s) => {
                self.walk_block(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::Synchronized(s), span));
            }
            other => out.push(HirStmt::new(other, span)),
        }
    }
}

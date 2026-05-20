//! Insert `HirExprKind::RefcountDec` at scope-exit for every local
//! binding typed `HirType::HeapShared`.
//!
//! Pairs with the codegen-side decrement-and-drop pattern in
//! `axle_codegen::hir_codegen::alloc::refcount`: when the strong
//! count reaches zero the codegen block invokes the destructor (if
//! any) then calls `axle_shared_free`.
//!
//! Insertion points:
//!
//! - **Fall-through** at the end of the block that declared the
//!   binding (skipped when the block already ends on a terminator).
//! - **Before `Return`** for every shared binding still in scope.
//!   Bindings that the returned expression still reads are skipped
//!   — the read must outlive the dec.
//! - **Before `Throw`** — same rule.
//!
//! Bindings inherited from the function's parameters are not dec'd:
//! the caller passed in an existing reference and keeps ownership
//! of the count.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, HirType, HirVisit, LocalId,
};

pub fn run(program: &mut HirProgram) {
    let mut cursor = program.next_node_id;
    for f in &mut program.functions {
        // A destructor must not decrement `this` — it would re-enter
        // the free path. Codegen invokes dtors with the receiver as
        // a borrow.
        if matches!(f.kind, HirFunctionKind::Destructor { .. }) {
            continue;
        }
        rewrite_function(f, &mut cursor);
    }
    program.next_node_id = cursor;
}

fn rewrite_function(f: &mut HirFunction, cursor: &mut u32) {
    let local_tys: Vec<(LocalId, HirType)> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    let mut walker = Walker {
        cursor,
        scopes: Vec::new(),
        local_tys,
    };
    walker.walk_block(&mut f.body);
}

struct Walker<'a> {
    cursor: &'a mut u32,
    /// Stack of per-block shared bindings (`LocalId`s in declaration
    /// order, popped LIFO at fall-through).
    scopes: Vec<Vec<LocalId>>,
    local_tys: Vec<(LocalId, HirType)>,
}

impl<'a> Walker<'a> {
    fn fresh_id(&mut self) -> HirNodeId {
        let id = HirNodeId::new(*self.cursor);
        *self.cursor += 1;
        id
    }

    fn walk_block(&mut self, block: &mut HirBlock) {
        self.scopes.push(Vec::new());

        let mut rewritten: Vec<HirStmt> = Vec::with_capacity(block.stmts.len() + 2);
        let stmts = std::mem::take(&mut block.stmts);
        for stmt in stmts {
            self.handle_stmt(stmt, &mut rewritten);
        }

        // Appending fall-through decs after a terminator would
        // produce unreachable IR and break codegen's invariant that
        // a terminator is the last stmt of its block.
        let ends_on_terminator = matches!(
            rewritten.last().map(|s| &s.kind),
            Some(HirStmtKind::Return(_))
                | Some(HirStmtKind::Throw(_))
                | Some(HirStmtKind::Break)
                | Some(HirStmtKind::Continue)
        );

        let scope = self.scopes.pop().expect("scope stack is non-empty");
        if !ends_on_terminator {
            for &local in scope.iter().rev() {
                let dec = self.mk_dec_stmt(local, block.span);
                rewritten.push(dec);
            }
        }
        block.stmts = rewritten;
    }

    fn handle_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if matches!(decl.ty, HirType::HeapShared(_)) {
                    self.scopes
                        .last_mut()
                        .expect("scope stack is non-empty")
                        .push(decl.local);
                }
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            }
            HirStmtKind::Return(expr) => {
                let referenced = expr.as_ref().map(collect_locals).unwrap_or_default();
                self.emit_exit_decs(out, &referenced, span);
                out.push(HirStmt::new(HirStmtKind::Return(expr), span));
            }
            HirStmtKind::Throw(expr) => {
                let referenced = collect_locals(&expr);
                self.emit_exit_decs(out, &referenced, span);
                out.push(HirStmt::new(HirStmtKind::Throw(expr), span));
            }
            HirStmtKind::If(mut s) => {
                self.walk_block(&mut s.then_block);
                if let Some(b) = s.else_block.as_mut() {
                    self.walk_block(b);
                }
                if let Some(else_if) = s.else_if.as_mut() {
                    let inner =
                        std::mem::replace(else_if.as_mut(), HirStmt::new(HirStmtKind::Error, span));
                    let mut scratch = Vec::new();
                    self.handle_stmt(inner, &mut scratch);
                    if let Some(first) = scratch.into_iter().next() {
                        *else_if.as_mut() = first;
                    }
                }
                out.push(HirStmt::new(HirStmtKind::If(s), span));
            }
            HirStmtKind::While(mut s) => {
                self.walk_block(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::While(s), span));
            }
            HirStmtKind::DoWhile(mut s) => {
                self.walk_block(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::DoWhile(s), span));
            }
            HirStmtKind::ForLoop(mut s) => {
                self.walk_block(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForLoop(s), span));
            }
            HirStmtKind::ForOf(mut s) => {
                self.walk_block(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForOf(s), span));
            }
            HirStmtKind::ForIn(mut s) => {
                self.walk_block(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForIn(s), span));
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

    /// Emit decs for every shared binding in scope, LIFO, skipping
    /// any that the exit expression still reads — decrementing a
    /// binding the caller is about to read would free its storage
    /// while it's still live.
    fn emit_exit_decs(&mut self, out: &mut Vec<HirStmt>, skip: &HashSet<LocalId>, span: Span) {
        let to_dec: Vec<LocalId> = self
            .scopes
            .iter()
            .rev()
            .flat_map(|s| s.iter().rev().copied())
            .filter(|id| !skip.contains(id))
            .collect();
        for local in to_dec {
            let dec = self.mk_dec_stmt(local, span);
            out.push(dec);
        }
    }

    fn mk_dec_stmt(&mut self, local: LocalId, span: Span) -> HirStmt {
        // Stamp the inner expression with the binding's recorded
        // `HeapShared<User(id)>` so codegen can peel the inner
        // `TypeId` for the destructor lookup.
        let local_ty = self
            .local_tys
            .iter()
            .find(|(id, _)| *id == local)
            .map(|(_, ty)| ty.clone())
            .unwrap_or_else(|| HirType::HeapShared(Box::new(HirType::Unit)));
        let inner = HirExpr::new(self.fresh_id(), span, local_ty, HirExprKind::Local(local));
        let dec = HirExpr::new(
            self.fresh_id(),
            span,
            HirType::Unit,
            HirExprKind::RefcountDec(Box::new(inner)),
        );
        HirStmt::new(HirStmtKind::Expression(dec), span)
    }
}

/// Collect every `LocalId` referenced (read) anywhere inside `expr`.
fn collect_locals(expr: &HirExpr) -> HashSet<LocalId> {
    let mut v = LocalCollector::default();
    v.visit_expr(expr);
    v.locals
}

#[derive(Default)]
struct LocalCollector {
    locals: HashSet<LocalId>,
}

impl HirVisit for LocalCollector {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = expr.kind {
            self.locals.insert(id);
        }
    }
}

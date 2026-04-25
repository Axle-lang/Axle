//! Flow-sensitive ownership tracker — vague 4 of the rearchitecture
//! (`AXLE_REARCHITECTURE.md` §3.7 / F-18).
//!
//! ## Lattice (planned)
//!
//! Each binding (local or `own<T>` parameter) follows:
//!
//! ```text
//!                   Live
//!                    │
//!        ┌───────────┼───────────┐
//!        │           │           │
//!     LiveOwned   LiveBorrow  LiveShared
//!        │           │           │
//!        └───────────┼───────────┘
//!                    │
//!                 Consumed         (own<T> passed / moved)
//!                    │
//!                 Dropped          (out-of-scope or explicit free())
//!
//!                 MaybeConsumed    (meet of two branches that disagree)
//! ```
//!
//! Diagnostics in the vague-4 catalog:
//!
//! - **E0501** — `own<T>` consumed multiple times. Refines [`super::consume`]
//!   by being control-flow-aware.
//! - **E0504** — `own<T>` argument from a `Borrowed` binding.
//! - **E0505** — Conditional consume.
//! - **E0506** — Use after free (read after `Dropped`).  **← this commit**
//! - **E0507** — Free in unreachable branch.
//! - **E0508** — Refcount imbalance.
//!
//! ## What's implemented today
//!
//! Linear (non-CFG-aware) intra-procedural pass that tracks each
//! `LocalId`'s drop state. A `HirStmtKind::Free(Local(id))` transitions
//! `id` to `Dropped`; a subsequent `HirExprKind::Local(id)` read fires
//! **E0506**. Branches are walked in source order without a meet —
//! enough to catch the trivial bug shape `let x = …; free(x); use(x);`
//! while keeping false positives off the existing samples.
//!
//! ## What's left
//!
//! Full CFG analysis with `meet` at branch joins, the Consumed/MaybeConsumed
//! transitions, and the E0501/E0504/E0505/E0507/E0508 diagnostics are
//! tracked under "vague 4 follow-up" — they require samples that exercise
//! every shape so the tracker can be enabled without spurious diagnostics
//! on user code. [`super::check`] does NOT call this entry point yet so
//! the new error class is opt-in until those samples land.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, HirStmt, HirStmtKind};
use std::collections::HashMap;

/// Run the flow-sensitive ownership tracker on a single function.
/// Linear pass for now — see module docs.
pub fn check_function(_program: &HirProgram, f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let local_names: HashMap<u32, String> = f
        .locals
        .iter()
        .map(|l| (l.id.0, l.name.clone()))
        .collect();
    let mut tracker = UseAfterFreeTracker {
        dropped: HashMap::new(),
        local_names: &local_names,
        errors,
    };
    tracker.visit_block(&f.body);
}

/// Linear walker that flags `free(x); ...; use(x)` shapes as E0506.
struct UseAfterFreeTracker<'a> {
    /// `LocalId.0 → span of the `free(x)` that dropped it`. Read on
    /// every subsequent local read so the diagnostic can point at the
    /// drop site as a related note in a future iteration.
    dropped: HashMap<u32, axle_diagnostics::Span>,
    /// Local id → declared name, for nicer diagnostics.
    local_names: &'a HashMap<u32, String>,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for UseAfterFreeTracker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Free(target) = &stmt.kind {
            // Walk the operand first so any read of the value-being-freed
            // (rare but possible in `free(x.next)` etc.) is visited
            // *before* we record the drop.
            walk_hir_expr(self, target);
            if let Some(local_id) = local_id_of(target) {
                self.dropped.insert(local_id, stmt.span);
            }
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = &expr.kind {
            if self.dropped.contains_key(&id.0) {
                let name = self
                    .local_names
                    .get(&id.0)
                    .cloned()
                    .unwrap_or_else(|| format!("local#{}", id.0));
                self.errors
                    .push(SemanticError::use_after_free(&name, expr.span));
            }
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Local(id) = lvalue {
            // A write to a freed local resurrects it — drop the
            // pending `Dropped` mark so subsequent reads are clean.
            self.dropped.remove(&id.0);
        }
        // Continue into nested lvalues (Field/Index/Deref/...).
        axle_hir::visitor::walk_hir_lvalue(self, lvalue);
    }
}

/// Walk both branches of an if/while/for-of/match in source order
/// without a meet — keeps the linear shape simple. A real CFG meet
/// is what vague-4-completion adds (`Consumed` vs `MaybeConsumed`
/// at joins).
#[allow(dead_code)]
fn walk_block_linearly(_block: &axle_hir::HirBlock, _t: &mut UseAfterFreeTracker<'_>) {
    // Currently unused — `HirVisit::visit_stmt` uses `walk_hir_stmt`
    // which already recurses through blocks. Kept as a hook for the
    // CFG-aware refinement.
}

/// If `expr` is a bare `Local(id)` (or peels through a no-op outer
/// wrapper), return the id. `None` for any other shape.
fn local_id_of(expr: &HirExpr) -> Option<u32> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(id.0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLocal,
        HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, LocalId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// Sanity: a function that frees `x` then reads `x` triggers E0506.
    #[test]
    fn use_after_free_emits_e0506() {
        // fn f() { let x : i32 = 0; free(x); _ = x; }
        let stmts = vec![
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
        ];
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, sp()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![HirLocal {
                id: LocalId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                span: sp(),
            }],
            span: sp(),
        };
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert_eq!(errors.len(), 1, "expected one E0506");
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0506);
    }

    /// Negative: a function that reads `x` then frees `x` (in that
    /// order) is fine.
    #[test]
    fn read_then_free_is_clean() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
        ];
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, sp()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![HirLocal {
                id: LocalId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                span: sp(),
            }],
            span: sp(),
        };
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert!(errors.is_empty(), "no E0506 expected: {:?}", errors);
    }
}

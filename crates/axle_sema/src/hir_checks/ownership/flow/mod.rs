//! Flow-sensitive ownership tracker.
//!
//! ## Lattice
//!
//! Each binding (local or parameter) follows:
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
//!                 Dropped          (free(x) explicit)
//!
//!                 MaybeConsumed    (meet of two branches that disagree)
//! ```
//!
//! ## Diagnostics emitted
//!
//! - **E0501** — `own<T>` consumed multiple times along a path. Refines
//!   the counter-based [`super::consume`] with branch awareness.
//! - **E0504** — `own<T>` argument from a `LiveBorrow` binding.
//! - **E0505** — Conditional consume: one branch consumed, another
//!   didn't, and a later read merges into `MaybeConsumed`.
//! - **E0506** — Use after `free(x)`.
//! - **E0508** — Refcount imbalance — `__retain(x)` ≠ `__release(x)`.
//!
//! E0507 (free in unreachable branch) needs full reachability analysis
//! and is queued as a follow-up.
//!
//! ## Algorithm
//!
//! Linear walk with explicit `meet` at `if`/`if-else` joins. Loops
//! iterate to fixpoint (max 8 turns) so a binding
//! consumed in iteration N and read in iteration N+1 is caught.
//!
//! ## Module layout
//!
//! Organized as a directory module:
//!
//! - [`state`]       — `BindingKey`, `BindingState`, `State`, lattice
//!   `meet`, `seed_params`, `dedupe_errors_from`.
//! - [`tracker`]     — the `Tracker` struct (deps + accumulators) +
//!   `name_of` / `emit_refcount_imbalance` impl methods.
//! - [`walk`]        — recursive walker (`walk_block`, `walk_stmt`,
//!   `walk_expr`, `walk_loop_body_fixpoint`, `walk_switch_branches`).
//! - [`diagnostics`] — per-node side-effects: `check_readable`,
//!   `apply_call_consume`, `apply_lvalue_write`, `key_of`.

mod diagnostics;
mod state;
mod tracker;
mod walk;

use crate::error::SemanticError;
use axle_hir::{HirFunction, HirProgram};
use std::collections::HashMap;

/// Run the flow-sensitive ownership tracker on a single function.
pub(super) fn check_function(
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // Build (id → name) maps for nicer diagnostics.
    let local_names: HashMap<u32, String> =
        f.locals.iter().map(|l| (l.id.0, l.name.clone())).collect();
    let param_names: HashMap<u32, String> =
        f.params.iter().map(|p| (p.id.0, p.name.clone())).collect();

    let mut state = state::State::default();
    state::seed_params(&f.params, &mut state);

    let mut tracker = tracker::Tracker {
        program,
        local_names: &local_names,
        param_names: &param_names,
        retain_counts: HashMap::new(),
        release_counts: HashMap::new(),
        errors,
        deferred_frames: Vec::new(),
    };

    walk::walk_block(&mut tracker, &f.body, &mut state);

    tracker.emit_refcount_imbalance(f);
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

    fn fn_with(stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            body: HirBlock::new(stmts, sp()),
            locals,
            span: sp(),
            ..Default::default()
        }
    }

    fn one_local(id: u32) -> Vec<HirLocal> {
        vec![HirLocal {
            id: LocalId::new(id),
            name: "x".into(),
            ty: HirType::I32,
            span: sp(),
            slot_class: axle_hir::SlotClass::default(),
            owns_ffi_string: false,
            static_buf_count: None,
            known_nonneg: false,
        }]
    }

    #[test]
    fn use_after_free_emits_e0506() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
        ];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0506);
    }

    /// `walk_loop_body_fixpoint` runs the body up to 8 times. Without
    /// dedup, every iteration re-emits the same `(code, span)`
    /// diagnostic — the user sees 8 copies of one E0506. After
    /// `dedupe_errors_from`, exactly one diagnostic must reach the
    /// caller.
    #[test]
    fn loop_fixpoint_emits_each_diagnostic_once() {
        use axle_hir::HirWhileStmt;
        // while (cond) { free(x); read(x); }
        // The lattice converges in 2 iterations: iter 1 sets x=Dropped,
        // iter 2 reads x → E0506. Without dedup, iter 3..8 keep firing.
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
                HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
            ],
            sp(),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: cond,
                body,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            sp(),
        )];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        let e0506_count = errors
            .iter()
            .filter(|e| e.code == crate::error::ErrorCode::E0506)
            .count();
        assert_eq!(
            e0506_count, 1,
            "fixpoint must emit each (code, span) once; got {} copies of E0506: {:?}",
            e0506_count, errors,
        );
    }

    #[test]
    fn read_then_free_is_clean() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
        ];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    #[test]
    fn refcount_imbalance_emits_e0508() {
        // __retain(x) ; __retain(x) ; __release(x)  → 2 retains, 1 release.
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountInc {
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                    },
                )),
                sp(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountInc {
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                    },
                )),
                sp(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountDec {
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                    },
                )),
                sp(),
            ),
        ];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0508);
    }

    /// Loop-rebind tracking. A local declared *outside* the loop,
    /// consumed in iteration N via `free`, then **rebound** at the
    /// start of iteration N+1, must NOT be flagged as use-after-free
    /// across the iteration boundary — the rebind restores
    /// `LiveOwned` before the read.
    ///
    /// Shape (flattened HIR):
    /// ```text
    /// while true {
    ///     x = local#0;     // re-bind (Assign restores LiveOwned)
    ///     read(x);
    ///     free(x);
    /// }
    /// ```
    /// The fixpoint widening must let the assign-then-free cycle
    /// converge without leaking `Dropped` across iterations.
    #[test]
    fn loop_rebind_does_not_flag_use_after_free() {
        use axle_hir::{HirAssignExpr, HirLValue, HirWhileStmt};
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(1),
                )),
            }),
        );
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(assign), sp()),
                HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
                HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
            ],
            sp(),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: cond,
                body,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            sp(),
        )];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        let e0506 = errors
            .iter()
            .filter(|e| e.code == crate::error::ErrorCode::E0506)
            .count();
        assert_eq!(
            e0506, 0,
            "rebind at top of loop body must clear the `Dropped` state \
             before the read; got {} E0506: {:?}",
            e0506, errors,
        );
    }

    #[test]
    fn balanced_refcount_is_clean() {
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountInc {
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                    },
                )),
                sp(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountDec {
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                    },
                )),
                sp(),
            ),
        ];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }
}

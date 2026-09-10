//! Flow-sensitive ownership tracker.
//!
//! ## Lattice
//!
//! Each binding (local or parameter) follows:
//!
//! ```text
//!                   Live
//!                    │
//!        ┌───────────┴───────────┐
//!        │                       │
//!     LiveOwned               LiveBorrow
//!        │                       │
//!        └───────────┬───────────┘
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
//!   `walk_expr`, `walk_loop_body_fixpoint`).
//! - [`diagnostics`] — per-node side-effects: `check_readable`,
//!   `apply_call_consume`, `apply_lvalue_write`, `key_of`.

mod diagnostics;
mod state;
mod tracker;
mod walk;

use std::collections::HashMap;

use axle_hir::{HirFunction, HirProgram};

use crate::error::SemanticError;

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
        params: &f.params,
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
    use crate::hir_checks::test_support::fn_with_locals as fn_with;
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLocal,
        HirNodeId, HirParameter, HirProgram, HirStmt, HirStmtKind, HirType, LocalId, ParamId,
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

    fn one_local(id: u32) -> Vec<HirLocal> {
        vec![HirLocal {
            id: LocalId::new(id),
            name: "x".into(),
            ty: HirType::I32,
            span: sp(),
            slot_class: axle_hir::SlotClass::default(),
            owns_ffi_string: false,
            static_buf_count: None,
            load_nonnull: false,
            ..Default::default()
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
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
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
                        nullability: Default::default(),
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                        atomicity: Default::default(),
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
                        nullability: Default::default(),
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                        atomicity: Default::default(),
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
                        nullability: Default::default(),
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                        atomicity: Default::default(),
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
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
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

    fn param_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    /// Caller-side parameter `x` with the given ownership annotation —
    /// `seed_params` turns it into the entry lattice state
    /// (`Owned` → `LiveOwned`, `Borrowed`/`Mutable` → `LiveBorrow`).
    fn caller_param(ownership: OwnershipKind) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            ownership,
            span: sp(),
            ..Default::default()
        }
    }

    /// Program holding one callee `consume(own p: i32)` at
    /// `FunctionId(0)` — the `own` parameter is what drives the
    /// `apply_call_consume` transitions on the caller's bindings.
    fn program_with_own_callee() -> HirProgram {
        let mut callee = fn_with(vec![], vec![]);
        callee.params = vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::I32,
            ownership: OwnershipKind::Owned,
            span: sp(),
            ..Default::default()
        }];
        let mut program = HirProgram::new();
        program.push_function(callee);
        program
    }

    /// `consume(arg)` — a call whose single argument feeds the `own`
    /// parameter of [`program_with_own_callee`]'s callee.
    fn call_own_callee(arg: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// `if true { consume(x); }` — consumes `x` on the then-path only;
    /// the missing else keeps the fall-through path live, so the join
    /// meets `Consumed × LiveOwned` into `MaybeConsumed`.
    fn conditional_consume_stmt() -> HirStmt {
        use axle_hir::stmt::HirIfStmt;
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(
                    vec![HirStmt::new(
                        HirStmtKind::Expression(call_own_callee(param_expr(0))),
                        sp(),
                    )],
                    sp(),
                ),
                else_arm: None,
            }),
            sp(),
        )
    }

    /// E0504 — the caller only borrows `x` (`LiveBorrow` entry state),
    /// so it cannot hand ownership to the callee's `own` parameter.
    #[test]
    fn test_flow_own_arg_from_borrowed_param_emits_e0504() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_own_callee(param_expr(0))),
            sp(),
        )];
        let mut f = fn_with(stmts, vec![]);
        f.params = vec![caller_param(OwnershipKind::Borrowed)];
        let mut errors = Vec::new();
        check_function(&program_with_own_callee(), &f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0504);
    }

    /// Boundary of E0504 — the identical call is legal when the caller
    /// itself owns the binding (`own x` parameter): the transfer is a
    /// silent `LiveOwned → Consumed` transition, no diagnostic.
    #[test]
    fn test_flow_own_arg_from_owned_param_is_clean() {
        let stmts = vec![HirStmt::new(
            HirStmtKind::Expression(call_own_callee(param_expr(0))),
            sp(),
        )];
        let mut f = fn_with(stmts, vec![]);
        f.params = vec![caller_param(OwnershipKind::Owned)];
        let mut errors = Vec::new();
        check_function(&program_with_own_callee(), &f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    /// E0505 — `if c { consume(x); } read(x);`: one branch consumed,
    /// the fall-through didn't, and the later read observes the
    /// `MaybeConsumed` join.
    #[test]
    fn test_flow_read_after_conditional_consume_emits_e0505() {
        let read = HirStmt::new(HirStmtKind::Expression(param_expr(0)), sp());
        let mut f = fn_with(vec![conditional_consume_stmt(), read], vec![]);
        f.params = vec![caller_param(OwnershipKind::Owned)];
        let mut errors = Vec::new();
        check_function(&program_with_own_callee(), &f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0505);
    }

    /// Boundary of E0505 — the conditional consume itself is legal:
    /// `MaybeConsumed` only becomes a diagnostic on a later read, so
    /// the same `if` with no subsequent use of `x` stays clean.
    #[test]
    fn test_flow_conditional_consume_without_read_is_clean() {
        let mut f = fn_with(vec![conditional_consume_stmt()], vec![]);
        f.params = vec![caller_param(OwnershipKind::Owned)];
        let mut errors = Vec::new();
        check_function(&program_with_own_callee(), &f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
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
                        nullability: Default::default(),
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                        atomicity: Default::default(),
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
                        nullability: Default::default(),
                        class_id: None,
                        inner: Box::new(local_expr(0)),
                        atomicity: Default::default(),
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

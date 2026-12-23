//! Structured abstract interpreter — drives the environment through a
//! function body and, in `RangeMode::Stamp`, elides provably-in-bounds index
//! checks.
//!
//! Straight-line code threads the environment left to right; an `if` starts
//! each branch from the environment its condition allows ([`super::narrow`]) and
//! joins at the merge the environments of the branches that fall through (an arm
//! that returns, throws or jumps does not reach it); a loop runs its body to a
//! **fixpoint with 0-threshold widening** (so it terminates) and then
//! stamps the body once with the converged loop-head invariant — an
//! over-approximation of every iteration's state, which is what makes an
//! elision inside a loop sound. Cap exhaustion falls back to the ⊤
//! environment (every index stays `Checked`).
//!
//! `break` and `continue` hand their environment to the loop that owns their
//! target (`jumps`); a `catch` or `finally` starts from a state that covers
//! every point its `try` can leave from.
//!
//! A `for-of` over a `lo..hi` range seeds its induction variable to
//! `[lo, hi-1]` (or `[lo, hi]` when inclusive) — but only when the loop
//! body never writes that variable, since a body reassignment would
//! invalidate the loop-control range assumption (mirrors the demotion in
//! `index_signedness`). A counter that body steps once per iteration is held to
//! `[c0, c0 + step * trips]` there too, which the widening alone would lose.

use axle_interval::Interval;

use axle_hir::program::HirFunction;
use axle_hir::query::return_sites::tail_is_a_return;
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};

use axle_sema_kernel::dataflow::loop_jumps::Jump;

use super::loop_exec::{exec_do_while, exec_for_loop, exec_for_of, exec_while};
use crate::hir_analyses::range::env::{env_set, join_env, Env};
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::jumps::record_jump;
use crate::hir_analyses::range::narrow::{condition_is_write_free, narrow_false, narrow_true};
use crate::hir_analyses::range::try_catch::exec_try_catch;
use crate::hir_analyses::range::{RangeCtx, RangeMode};

/// Interpret a block, threading `env` through its statements and trailing
/// expression. Returns the exit environment.
///
/// A **nested** block's trailing expression is a block *value*; only a
/// function body's is a return, which is why the return recording lives in
/// [`exec_function_body`] and not here.
pub(crate) fn exec_block(ctx: &RangeCtx, block: &mut HirBlock, env: Env, mode: RangeMode) -> Env {
    let mut env = exec_stmts(ctx, &mut block.stmts, env, mode);

    if let Some(result) = &mut block.result {
        eval(ctx, &mut env, result, mode);
    }
    env
}

/// Interpret a **function body**: [`exec_block`], except its trailing
/// expression is a *return value* and is recorded as one.
///
/// The two return carriers are enumerated by
/// [`axle_hir::query::return_sites`], and this is the second of them. Recording
/// only `HirStmtKind::Return` — the shape a statement walk finds — made the
/// summary producer join over a proper subset of the returns while believing it
/// had them all, which is a claim the tail path breaks rather than a bound it
/// merely misses.
pub(crate) fn exec_function_body(
    ctx: &RangeCtx,
    f: &mut HirFunction,
    env: Env,
    mode: RangeMode,
) -> Env {
    let tail_returns = tail_is_a_return(f);
    let mut env = exec_stmts(ctx, &mut f.body.stmts, env, mode);

    if let Some(result) = &mut f.body.result {
        let iv = eval(ctx, &mut env, result, mode);
        if mode.stamps() && tail_returns {
            ctx.mark_return(result.id, iv);
        }
    }
    env
}

/// Thread `env` through `stmts` left to right.
pub(super) fn exec_stmts(ctx: &RangeCtx, stmts: &mut [HirStmt], env: Env, mode: RangeMode) -> Env {
    stmts
        .iter_mut()
        .fold(env, |env, stmt| exec_stmt(ctx, stmt, env, mode))
}

/// Interpret one statement: `env` is the state before it, the result the state
/// after it.
pub(super) fn exec_stmt(ctx: &RangeCtx, stmt: &mut HirStmt, mut env: Env, mode: RangeMode) -> Env {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(d) => {
            let iv = match &mut d.init {
                Some(init) => eval(ctx, &mut env, init, mode),
                None => Interval::top(),
            };
            env_set(&mut env, ctx, d.local, iv);

            if let Some(init) = &d.init {
                ctx.bind_held_range(&mut env, d.local, init);
            }
            env
        }
        HirStmtKind::Expression(e) => {
            eval(ctx, &mut env, e, mode);
            env
        }
        HirStmtKind::Return(opt) => {
            if let Some(e) = opt {
                let iv = eval(ctx, &mut env, e, mode);

                // The returned value is a *role* a consumer asks about, and it
                // reaches the summary producer only if recorded here. Recorded
                // **unfiltered** by type so the set is exactly `query::return_sites`'s:
                // a filtered-out node would read downstream as "never interpreted".
                if mode.stamps() {
                    ctx.mark_return(e.id, iv);
                }
            }
            env
        }
        HirStmtKind::If(i) => {
            eval(ctx, &mut env, &mut i.condition, mode);
            let (mut on_true, mut on_false) = (env.clone(), env);

            if condition_is_write_free(&i.condition) {
                narrow_true(ctx, &mut on_true, &i.condition);
                narrow_false(ctx, &mut on_false, &i.condition);
            }

            let then_flow = ArmFlow::of(i.then_block.leaves_join());
            let else_flow = match &i.else_arm {
                Some(HirElse::Block(b)) => ArmFlow::of(b.leaves_join()),
                Some(HirElse::ElseIf(s)) => ArmFlow::of(s.leaves_join()),
                None => ArmFlow::Continues,
            };

            let then_env = exec_block(ctx, &mut i.then_block, on_true, mode);
            let else_env = match &mut i.else_arm {
                Some(HirElse::Block(b)) => exec_block(ctx, b, on_false, mode),
                Some(HirElse::ElseIf(s)) => exec_stmt(ctx, s, on_false, mode),
                None => on_false,
            };
            merge_branches(then_env, then_flow, else_env, else_flow)
        }
        HirStmtKind::While(w) => exec_while(ctx, w, env, mode),
        HirStmtKind::DoWhile(dw) => exec_do_while(ctx, dw, env, mode),
        HirStmtKind::ForLoop(fl) => exec_for_loop(ctx, fl, env, mode),
        HirStmtKind::ForOf(fo) => exec_for_of(ctx, fo, env, mode),
        HirStmtKind::Throw(t) => {
            eval(ctx, &mut env, &mut t.value, mode);
            env
        }
        HirStmtKind::TryCatch(tc) => exec_try_catch(ctx, tc, env, mode),
        HirStmtKind::Synchronized(s) => {
            eval(ctx, &mut env, &mut s.lock, mode);
            exec_block(ctx, &mut s.body, env, mode)
        }
        HirStmtKind::SuperCall(sc) => {
            for a in &mut sc.args {
                eval(ctx, &mut env, a, mode);
            }
            env
        }
        HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => exec_block(ctx, b, env, mode),
        HirStmtKind::Defer(inner) => {
            // A deferred statement runs at scope exit, reading whatever the locals
            // hold *then*, so the environment captured here is stale — an index
            // proven in-bounds against it could be out-of-bounds at the real
            // execution. Walk with `RangeMode::Measure` so nothing inside is elided.
            let _ = exec_stmt(ctx, inner, env.clone(), RangeMode::Measure);
            env
        }

        // A reclaim reads the slot the store beside it writes: an index site,
        // compiler-inserted or not, so its index needs an interval like any
        // other.
        HirStmtKind::ReclaimSlot { place, .. } => {
            eval(ctx, &mut env, place, mode);
            env
        }

        // The statement after a jump is not reached from it, so passing the env
        // on only widens what follows — sound; the target gets the state.
        HirStmtKind::Break => {
            record_jump(ctx, Jump::Break, &env);
            env
        }
        HirStmtKind::Continue => {
            record_jump(ctx, Jump::Continue, &env);
            env
        }

        // Compiler-inserted releases carry no index site of their own and
        // write no tracked scalar local — pass the env through unchanged.
        HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::CancelFutureHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropTraitObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => env,
    }
}

/// Whether an `if` arm reaches the statement after the `if`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArmFlow {
    /// The arm falls through to what follows.
    Continues,
    /// The arm ends in a `return`, a `throw`, a `break` or a `continue`.
    Leaves,
}

impl ArmFlow {
    /// The flow of an arm the HIR answers `leaves_join` for.
    fn of(leaves_join: bool) -> Self {
        match leaves_join {
            true => ArmFlow::Leaves,
            false => ArmFlow::Continues,
        }
    }
}

/// The state after an `if`: the join of the two arms, minus an arm that leaves
/// the statement by a `return`, a `throw`, a `break` or a `continue` — what
/// follows the `if` is reached only through the other arm, which is how
/// `if (x < 0 || x >= 28) { return 0; }` proves `x` inside `[0, 27]` after it.
///
/// A jump hands its own state to its target when it executes
/// ([`record_jump`]), so dropping the arm here loses nothing a loop needs. When
/// both arms leave, nothing follows, and the join is the harmless answer.
fn merge_branches(then_env: Env, then_flow: ArmFlow, else_env: Env, else_flow: ArmFlow) -> Env {
    match (then_flow, else_flow) {
        (ArmFlow::Leaves, ArmFlow::Continues) => else_env,
        (ArmFlow::Continues, ArmFlow::Leaves) => then_env,
        (ArmFlow::Leaves, ArmFlow::Leaves) | (ArmFlow::Continues, ArmFlow::Continues) => {
            join_env(&then_env, &else_env)
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::{ArithOp, CmpOp, CompoundOp};
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::{HirCmpBinary, HirCompoundExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::stmt::HirIfStmt;

    use super::*;
    use crate::hir_analyses::range::env::env_get;

    fn ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default())
    }

    fn remainder_local() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn i32_lit(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    /// `if (<lhs> < 0) { m += 17; }` over local 0.
    fn corrected_if(lhs: HirExpr) -> HirStmt {
        let condition = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(lhs),
                rhs: Box::new(i32_lit(0)),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
            }),
        );
        let correction = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Compound(HirCompoundExpr {
                exactness: Default::default(),
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(i32_lit(17)),
            }),
        );
        let then_block = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(correction),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition,
                then_block,
                else_arm: None,
            }),
            Span::dummy(),
        )
    }

    fn after_correction(mut stmt: HirStmt) -> Interval {
        let ctx = ctx();
        let mut env = Env::new();
        env_set(&mut env, &ctx, LocalId::new(0), Interval::range(-16, 16));
        let out = exec_stmt(&ctx, &mut stmt, env, RangeMode::Measure);
        env_get(&out, &ctx, LocalId::new(0))
    }

    #[test]
    fn test_exec_if_correcting_a_negative_remainder_lands_in_the_divisor_range() {
        // m in [-16, 16]; the then-branch sees [-16, -1] and adds 17 → [1, 16];
        // the fall-through sees [0, 16]; the join is [0, 16].
        assert_eq!(
            after_correction(corrected_if(remainder_local())),
            Interval::range(0, 16)
        );
    }

    #[test]
    fn test_exec_if_with_a_condition_no_local_names_keeps_the_wide_join() {
        // `m * m < 0` names no local, so neither branch is narrowed: the
        // then-branch adds 17 to the whole of [-16, 16].
        let squared = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
                div: Default::default(),
                op: ArithOp::Mul,
                lhs: Box::new(remainder_local()),
                rhs: Box::new(remainder_local()),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        );
        assert_eq!(
            after_correction(corrected_if(squared)),
            Interval::range(-16, 33)
        );
    }
}

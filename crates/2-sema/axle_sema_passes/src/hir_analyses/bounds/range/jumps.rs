//! Where `break` and `continue` send the environment.
//!
//! A jump does not fall through to the statement after it: `continue` reaches
//! the loop's next step (its head, or a `for`'s update first) and `break` the
//! statement after the loop. The structured interpreter threads one
//! environment left to right, so a jump's state is collected here, per loop
//! body, and handed to the loop that owns the target. Left on the fall-through
//! path instead, a `continue` never reaches the loop head: a local it carries
//! past an assignment that follows it keeps the value that assignment gives,
//! and the fixpoint converges on a range the program leaves.
//!
//! Entry: every loop body is interpreted through [`exec_loop_body`]. Exit: the
//! state reaching the next step and the state reaching the loop exit each
//! over-approximate every jump taken towards them. A jump outside any frame
//! is recorded nowhere, which is sound only because sema accepts no
//! `break` / `continue` outside a loop.

use axle_sema_kernel::dataflow::loop_jumps::{Jump, LoopFrame, Recorded};

use crate::hir_analyses::range::env::{join_env, Env};
use crate::hir_analyses::range::RangeCtx;

/// The joined states the jumps of one frame carried, per target. `None` is
/// "no jump of that kind", which is not the same as ⊤.
#[derive(Debug, Default)]
pub(super) struct PendingJumps {
    continued: Option<Env>,
    broken: Option<Env>,
}

impl PendingJumps {
    /// The frame a walk closed, each target's states joined in the order the
    /// jumps were met.
    fn of(frame: LoopFrame<Env>) -> Self {
        PendingJumps {
            continued: Self::joined(frame.continues),
            broken: Self::joined(frame.breaks),
        }
    }

    fn joined(states: Vec<Env>) -> Option<Env> {
        states
            .into_iter()
            .reduce(|prior, next| join_env(&prior, &next))
    }
}

/// One loop body's outcome.
pub(super) struct BodyExit {
    /// The body's fall-through exit joined with every `continue`: what reaches
    /// the loop's next step.
    pub(super) next_step: Env,
    /// The join of every `break`, if any: what reaches the loop exit besides
    /// the guard's own exit.
    pub(super) broken: Option<Env>,
}

/// Interpret one loop body with its own jump frame.
pub(super) fn exec_loop_body(ctx: &RangeCtx, run: impl FnOnce() -> Env) -> BodyExit {
    let (fall_through, jumps) = collect_jumps(ctx, run);
    let next_step = match &jumps.continued {
        Some(continued) => join_env(&fall_through, continued),
        None => fall_through,
    };
    BodyExit {
        next_step,
        broken: jumps.broken,
    }
}

/// Run `run` with a fresh jump frame and return what it recorded. A `finally`
/// uses this to intercept the jumps that leave through it.
pub(super) fn collect_jumps(ctx: &RangeCtx, run: impl FnOnce() -> Env) -> (Env, PendingJumps) {
    ctx.jump_frames.borrow_mut().open(());
    let out = run();
    let frame = ctx.jump_frames.borrow_mut().close().expect(
        "the frame opened above is the innermost one: every open is paired with this close",
    );
    (out, PendingJumps::of(frame))
}

/// Record `env` as the state `jump` carries to its target.
pub(super) fn record_jump(ctx: &RangeCtx, jump: Jump, env: &Env) {
    match ctx.jump_frames.borrow_mut().record(jump, env.clone()) {
        // A jump outside every loop is refused by the `break` / `continue`
        // check; the kernel leaves its frames untouched, so nothing is lost.
        Recorded::InLoop | Recorded::OutsideEveryLoop => {}
    }
}

/// Hand the jumps a `finally` intercepted to the enclosing frame, each after
/// `finally` has run on it: a jump that leaves a `try` runs the `finally` on
/// its way out.
pub(super) fn forward_through_finally(
    ctx: &RangeCtx,
    jumps: PendingJumps,
    mut finally: impl FnMut(Env) -> Env,
) {
    for (jump, state) in [
        (Jump::Continue, jumps.continued),
        (Jump::Break, jumps.broken),
    ] {
        if let Some(state) = state {
            let after = finally(state);
            record_jump(ctx, jump, &after);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir_core::ids::LocalId;
    use axle_interval::Interval;

    use super::*;
    use crate::hir_analyses::range::env::{env_get, env_set};

    fn env_with(ctx: &RangeCtx, value: i128) -> Env {
        let mut env = Env::new();
        env_set(&mut env, ctx, LocalId::new(0), Interval::constant(value));
        env
    }

    #[test]
    fn test_exec_loop_body_continue_joins_into_next_step() {
        let ctx = RangeCtx::for_test(HashSet::new());
        let exit = exec_loop_body(&ctx, || {
            record_jump(&ctx, Jump::Continue, &env_with(&ctx, 3));
            env_with(&ctx, 0)
        });
        assert_eq!(
            env_get(&exit.next_step, &ctx, LocalId::new(0)),
            Interval::range(0, 3)
        );
        assert!(exit.broken.is_none());
    }

    #[test]
    fn test_exec_loop_body_break_stays_out_of_next_step() {
        let ctx = RangeCtx::for_test(HashSet::new());
        let exit = exec_loop_body(&ctx, || {
            record_jump(&ctx, Jump::Break, &env_with(&ctx, 7));
            env_with(&ctx, 0)
        });
        assert_eq!(
            env_get(&exit.next_step, &ctx, LocalId::new(0)),
            Interval::constant(0)
        );
        let broken = exit.broken.expect("the break was recorded");
        assert_eq!(
            env_get(&broken, &ctx, LocalId::new(0)),
            Interval::constant(7)
        );
    }

    #[test]
    fn test_record_jump_outside_every_loop_leaves_no_frame_and_no_state() {
        let ctx = RangeCtx::for_test(HashSet::new());
        record_jump(&ctx, Jump::Break, &env_with(&ctx, 9));
        assert!(ctx.jump_frames.borrow().innermost().is_none());
        let exit = exec_loop_body(&ctx, || env_with(&ctx, 1));
        assert!(exit.broken.is_none(), "the stray jump reached a later loop");
        assert_eq!(
            env_get(&exit.next_step, &ctx, LocalId::new(0)),
            Interval::constant(1)
        );
    }

    #[test]
    fn test_record_jump_nested_frame_does_not_reach_outer_frame() {
        let ctx = RangeCtx::for_test(HashSet::new());
        let outer = exec_loop_body(&ctx, || {
            let inner = exec_loop_body(&ctx, || {
                record_jump(&ctx, Jump::Continue, &env_with(&ctx, 9));
                env_with(&ctx, 1)
            });
            inner.next_step
        });
        assert_eq!(
            env_get(&outer.next_step, &ctx, LocalId::new(0)),
            Interval::range(1, 9)
        );
        assert!(ctx.jump_frames.borrow().innermost().is_none());
    }

    #[test]
    fn test_forward_through_finally_applies_finally_before_recording() {
        let ctx = RangeCtx::for_test(HashSet::new());
        let exit = exec_loop_body(&ctx, || {
            let (fall_through, jumps) = collect_jumps(&ctx, || {
                record_jump(&ctx, Jump::Continue, &env_with(&ctx, 1));
                env_with(&ctx, 1)
            });
            forward_through_finally(&ctx, jumps, |_| env_with(&ctx, 100));
            fall_through
        });
        assert_eq!(
            env_get(&exit.next_step, &ctx, LocalId::new(0)),
            Interval::range(1, 100)
        );
    }
}

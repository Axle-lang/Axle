//! The environments a `try` statement's handlers and `finally` start from.
//!
//! A throw can leave a `try` block at any statement, so no single program
//! point stands for "where the handler was entered from". What is known at
//! every such point is that a local the block never writes still holds its
//! pre-`try` value; the entry states here are the pre-`try` environment with
//! everything else forgotten. Entry: `env` is the state before the `try`.
//! Exit: the state after the whole statement on the fall-through path, with
//! every loop jump out of it already handed to the enclosing loop.

use std::collections::HashSet;

use axle_hir::{collect_binding_writes, HirTryCatchStmt, LocalId};

use axle_sema_kernel::interval::Interval;

use crate::hir_analyses::range::env::{join_env, Env};
use crate::hir_analyses::range::interp::exec_block;
use crate::hir_analyses::range::jumps::{collect_jumps, forward_through_finally};
use crate::hir_analyses::range::{RangeCtx, RangeMode};

/// Interpret a `try` / `catch` / `finally`.
///
/// A throw can leave the `try` block at any point, and at every such point a
/// local the block never writes still holds its pre-`try` value while any
/// other may hold anything. A handler therefore starts from the pre-`try`
/// environment with the block's written locals forgotten. The same reasoning
/// over the handlers too covers every way into the `finally` — fall-through,
/// an exception nothing catches, a `return`, a loop jump — so the `finally` is
/// stamped under that state joined with the fall-through one, and each loop
/// jump reaches its target only after the `finally` has run on it.
pub(super) fn exec_try_catch(
    ctx: &RangeCtx,
    tc: &mut HirTryCatchStmt,
    env: Env,
    mode: RangeMode,
) -> Env {
    let mut written = collect_binding_writes(&tc.try_block).locals;
    let thrown = forget(&env, &written);
    let (merged, jumps) = collect_jumps(ctx, || {
        let mut merged = exec_block(ctx, &mut tc.try_block, env.clone(), mode);
        for clause in &mut tc.catches {
            let handled = exec_block(ctx, &mut clause.body, thrown.clone(), mode);
            merged = join_env(&merged, &handled);
        }
        merged
    });
    let Some(finally) = &mut tc.finally_block else {
        forward_through_finally(ctx, jumps, |state| state);
        return merged;
    };
    for clause in &tc.catches {
        written.extend(collect_binding_writes(&clause.body).locals);
    }
    let escaped = forget(&env, &written);
    forward_through_finally(ctx, jumps, |state| {
        exec_block(ctx, finally, state, RangeMode::Measure)
    });
    let _ = exec_block(ctx, finally, join_env(&merged, &escaped), mode);
    exec_block(ctx, finally, merged, RangeMode::Measure)
}

/// `env` with every local in `written` back to ⊤.
fn forget(env: &Env, written: &HashSet<LocalId>) -> Env {
    let mut out = env.clone();
    for id in written {
        out.set(*id, Interval::top());
    }
    out
}

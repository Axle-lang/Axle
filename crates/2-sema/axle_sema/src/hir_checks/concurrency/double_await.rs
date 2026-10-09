//! Linear-use analysis for `Future<T>` handles (**E0510**).
//!
//! A handle is one-shot: the runtime drains its slot on the first
//! consumption, and a second one reads through an entry already released.
//! The consuming forms are `await f`, `f.timeout(ms)`, and `Async::all(fs)` /
//! `await all fs`, which drains every element of `fs` when it mints the join.
//!
//! What the walk names, per function:
//!
//! - **bindings** — a local or parameter typed `Future<T>`, or an array of
//!   them; a copy (`let g = f;`) names the same handle as its source;
//! - **elements** — `fs[c]` at a constant index is its own slot, `fs[i]` at a
//!   run-time index is refused only once the whole array is drained;
//! - **calls** — a call to a function that drains a parameter on every normal
//!   return (its summary, `summary`) drains the handle passed there.
//!
//! The verdict is **must**: a second consumption is reported only when every
//! path reaching it drained the handle, so two consumptions on exclusive
//! paths — or correlated ones, `if c { await f; } if !c { await f; }` — are
//! not refused. A consumption reached on some paths only (`if c { await f; }
//! await f;`) is left to the runtime, which raises `IllegalStateException`
//! at the second; so is a handle reached through a field, a call result or a
//! collection, which no binding names.
//!
//! The walk itself is `walk`, its per-path state `flow`, the tracked
//! bindings `handles`.

mod flow;
mod handles;
mod summary;
#[cfg(test)]
mod tests;
mod walk;

use std::collections::HashSet;

use axle_hir::{HirExpr, HirFunction, HirProgram, LocalId};

use crate::error::SemanticError;
use crate::hir_checks::harness;
use flow::Binding;
use handles::Handles;
use summary::ParamSummaries;
use walk::DoubleConsume;

/// Run the double-consumption check on every user function in `program`.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let summaries = summary::param_consumption(program);
    harness::for_each_user_function(program, errors, |f, errors| {
        check_function(&summaries, f, errors);
    });
}

/// The handle locals of `f` minted from a launch `marks_launch` recognises that
/// some exit of the function reaches without the binding being read since.
///
/// An exit is a `return`, the end of the body, or a `throw` outside every
/// `try`. The question is deliberately weaker than "never drained": any reading
/// of the binding — an `await`, a hand-over to a callee, a copy, a store, a
/// return — settles it, because each leaves the handle with someone who can
/// drain it, and what is refused is a handle that dies with the frame untouched.
/// The walk is the one E0510 runs, so its branches, loops and `try` are the same
/// paths.
pub(in crate::hir_checks) fn handles_unread_at_exit(
    f: &HirFunction,
    marks_launch: &dyn Fn(&HirExpr) -> bool,
) -> HashSet<LocalId> {
    let handles = Handles::of(f);
    if handles.is_empty() {
        return HashSet::new();
    }
    let none = ParamSummaries::new();
    let outcome = DoubleConsume::new(&handles, &none)
        .tracking_launches(marks_launch)
        .run(&f.body);
    [outcome.exits, outcome.throws]
        .iter()
        .flatten()
        .flat_map(|flow| flow.pending())
        .filter_map(|binding| match binding {
            Binding::Local(id) => Some(id),
            Binding::Param(_) => None,
        })
        .collect()
}

fn check_function(summaries: &ParamSummaries, f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let handles = Handles::of(f);
    if handles.is_empty() {
        return;
    }
    errors.extend(DoubleConsume::new(&handles, summaries).run(&f.body).errors);
}

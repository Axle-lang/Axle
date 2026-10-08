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

use axle_hir::{HirFunction, HirProgram};

use crate::error::SemanticError;
use crate::hir_checks::harness;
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

fn check_function(summaries: &ParamSummaries, f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let handles = Handles::of(f);
    if handles.is_empty() {
        return;
    }
    errors.extend(DoubleConsume::new(&handles, summaries).run(&f.body).errors);
}

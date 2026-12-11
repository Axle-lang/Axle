//! Linear-use walk over `Future<T>` handles — the shared mechanism behind **E0510**
//! and the release of an abandoned handle.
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
//!
//! Two consumers read it: `hir_checks::double_await` (a second consumption,
//! E0510) and, through [`handles_unread_at_exit`], `async_check` (E0769) and
//! drop-insertion (the abandoned-handle cancel). Neither owns it.

mod flow;
mod handles;
mod summary;
mod walk;

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, HirProgram};

use crate::error::SemanticError;
use flow::{Binding, Flow};
use handles::Handles;
use walk::DoubleConsume;

pub(crate) use summary::ParamSummaries;

/// The parameters each summarised function drains on every normal return.
pub(crate) fn param_summaries(program: &HirProgram) -> ParamSummaries {
    summary::param_consumption(program)
}

/// Which reading of a launch-minted handle's unread state a caller asks for.
///
/// The two are duals, and neither refines the other: a handle read on one path
/// is [`Unread::SomePath`] but not [`Unread::EveryPath`]. A caller picks the one
/// its own emission can honour — a refusal may fire on a single path, a release
/// emitted once at a shared exit may not.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Unread {
    /// A binding **some** path out of the function reaches without reading it.
    /// E0769's polarity: one path that abandons the handle is enough for a task
    /// to outlive the local it borrows.
    SomePath,
    /// A binding **every** path out of the function reaches without reading it.
    /// The release's polarity: `CancelFutureHandle` is emitted once at a scope
    /// exit every reaching path shares, so a handle read on any one path is left
    /// to the owner that read it. A copy (`let h = g;`) is a hand-over of the
    /// same one-shot handle, not a reading: the reservation follows the owner
    /// and the release stays owed until some name actually consumes it.
    EveryPath,
}

/// The handle locals of `f` minted from a launch `marks_launch` recognises that
/// an exit of the function reaches without the binding being read, under
/// `unread`'s polarity.
///
/// An exit is a `return`, the end of the body, or a `throw` outside every
/// `try`. The question is deliberately weaker than "never drained": a reading
/// of the binding — an `await`, a hand-over to a callee, a store, a return —
/// settles it, because each leaves the handle with someone who can drain it. A
/// copy (`let h = g;`) is the exception under [`Unread::EveryPath`]: it hands
/// the same one-shot handle to a second name, so the reservation follows the
/// handle's owner and the release stays owed until a name consumes it. E0769's
/// polarity keeps the copy as a reading, because a refusal fires when one path
/// abandons a borrow and the copy leaves that task with a surviving owner.
/// Which exits count is the same under both polarities; the readings that
/// settle and the join differ.
pub(crate) fn handles_unread_at_exit(
    f: &HirFunction,
    marks_launch: &dyn Fn(&HirExpr) -> bool,
    unread: Unread,
) -> HashSet<LocalId> {
    let handles = Handles::of(f);
    if handles.is_empty() {
        return HashSet::new();
    }
    let none = ParamSummaries::new();
    let outcome = DoubleConsume::new(&handles, &none)
        .tracking_launches(marks_launch)
        .run(&f.body);
    // Exits: the normal ones plus every `throw` outside a `try`. The release
    // votes across them (a handle read on any exit is not abandoned); an exit
    // the binding was never minted on takes no part.
    let exit_flows: Vec<&Flow> = outcome.exits.iter().chain(outcome.throws.iter()).collect();
    let bindings: HashSet<Binding> = match unread {
        Unread::SomePath => exit_flows
            .iter()
            .flat_map(|flow| flow.unread(Unread::SomePath))
            .collect(),
        Unread::EveryPath => exit_flows
            .iter()
            .flat_map(|flow| flow.unread(Unread::EveryPath))
            .filter(|b| exit_flows.iter().all(|flow| flow.unread_or_unminted(*b)))
            .collect(),
    };
    bindings
        .into_iter()
        .filter_map(|binding| match binding {
            Binding::Local(id) => Some(id),
            Binding::Param(_) => None,
        })
        .collect()
}

/// Report every second consumption of a `Future<T>` handle in `f` (**E0510**).
pub(crate) fn check_function(
    summaries: &ParamSummaries,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let handles = Handles::of(f);
    if handles.is_empty() {
        return;
    }
    errors.extend(DoubleConsume::new(&handles, summaries).run(&f.body).errors);
}

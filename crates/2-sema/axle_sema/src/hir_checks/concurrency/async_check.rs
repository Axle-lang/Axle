//! Structural gates on `async fn` bodies (and their callers) — the
//! restrictions the coroutine state machine cannot express.
//!
//! Runs as a blocking check (after `DoubleAwait` and `drop_insertion`, whose
//! synthesized cleanups the async rules see); the async-lowering
//! transform that rewrites the bodies relies on every rule here
//! having already rejected the unsupported shapes:
//!
//! * **E0721** — `await` inside a loop: the flat loop+dispatch
//!   machine cannot re-enter the middle of a structured loop without
//!   goto / full CFG conversion.
//! * **E0722** — `await` inside `defer` / `synchronized`, or a `try`
//!   carrying a `finally`: these fire cleanup at scope exit, and a
//!   suspension *is* an exit, so the protected scope would replay at
//!   every suspend. A `try (r : T = …)` resource's close is a `defer`,
//!   so it is gated through that spelling; an `await` in the resource
//!   *body* is an ordinary block await and is not. A bare
//!   `try`/`catch` (no `finally`) is **not** gated: the resume
//!   function re-establishes the catch dispatch block on every entry,
//!   so an `await` consumed inside the `try` routes its throw to the
//!   catch within the same invocation (see
//!   `transforms/async-exceptions.md`).
//! * **E0723** — `async fn main`: the process entry point cannot be
//!   a lazily-pumped coroutine.
//! * **E0725** — arena allocation in an async body: the arena resets
//!   at every function exit, and a suspension IS an exit — an
//!   arena-backed value would dangle across the await.
//! * **E0726** — an `async fn` with no suspension point (`await`,
//!   `.timeout(...)`): the machine would be a single state,
//!   i.e. a plain function paying frame + handle overhead for nothing —
//!   drop the `async`.
//! * **E0729** — a `spawn` or `await` result whose type has no defined
//!   transport across the uniform `i64` handle ABI the thunk widens
//!   into. The set is [`HirType::is_handle_portable`]'s, which codegen's
//!   widen / narrow round-trip reads too.
//! * **E0767** — an `async fn` body reaches an ordinary function whose own
//!   frame suspends, by any number of direct calls (a constructor run by
//!   `new T(args)` included): the shapes E0721 / E0722 refuse inline, since
//!   the callee's frame and the machine would share one stack. The fact is
//!   the callee body's (`axle_hir_facts::call::suspending`); a `spawn`'s
//!   target, of any shape, is exempt — it runs on the task's own frame. A
//!   target the program cannot name, or a callee whose frame holds one, is
//!   refused too: whether it leaves the stack cannot be decided. A destructor
//!   or handle release that `drop_insertion` runs at a scope exit counts as a
//!   call on that frame, which is why this check follows it.
//! * **E0769** — in any body, a task's handle leaves the frame, or dies with it
//!   unread on some path out, while the task borrows a local the frame keeps
//!   (`lent_launch`, read off the launch's `ArgHandover::Lent` stamp, or, for a
//!   direct `async fn` call, off the caller's own release predicate).
//!
//! The walker itself lives in `async_rules`, the diagnostic's subject in
//! `async_callee_name`, the teardown rule in `async_cleanup`; this module derives the shared facts and wires the
//! walks.

mod async_callee_name;
mod async_cleanup;
mod async_rules;
mod lent_launch;

use std::collections::HashMap;

use axle_hir::{FunctionId, HirProgram, TypeId};

use axle_hir_facts::call::from_hir::TraitPolicy;
use axle_hir_facts::call::suspending::{self, SuspendingFrames};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use axle_sema_kernel::graph::cfg::CfgError;

use crate::error::SemanticError;
use crate::hir_analyses::trait_dispatch_rows::build_by_trait;
use crate::hir_checks::harness;

/// Walk the program and push an error per violated async rule.
///
/// A suspension graph that cannot be built is a compiler bug, never a
/// verdict: E0767 is then undecidable, so every `async fn` — the only bodies
/// that ask it — carries the internal error at its own span, and every other
/// rule still runs, since none of them reads the graph.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // Derived once for every body walk; the rows are built, not read, since
    // `program.trait_dispatch_rows` is assigned after this check.
    let rows = build_by_trait(program);
    let derived = suspending::derive(program, TraitPolicy::Expand(&rows));
    check_under(program, errors, &rows, derived);
}

/// [`check`] once the suspension fact has been derived, or has failed to be.
///
/// Apart from the derivation so a test can hand it a failed one: no real
/// program makes the graph unbuildable.
fn check_under(
    program: &HirProgram,
    errors: &mut Vec<SemanticError>,
    rows: &HashMap<TypeId, Vec<Vec<FunctionId>>>,
    derived: Result<SuspendingFrames, CfgError>,
) {
    let (frames, unbuildable) = match derived {
        Ok(frames) => (Some(frames), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let ownership = OwnershipFacts::build(program);
    let launches = lent_launch::LaunchFacts::build(program, &ownership);
    harness::for_each_user_function(program, errors, |f, errors| {
        if let Some(detail) = unbuildable.as_deref().filter(|_| f.is_async) {
            errors.push(SemanticError::suspension_graph_unbuildable(detail, f.span));
        }
        async_rules::run(program, errors, frames.as_ref(), rows, f);
        lent_launch::run(&launches, errors, f);
    });
}

#[cfg(test)]
mod tests;

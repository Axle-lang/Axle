//! Structural gates on `async fn` bodies (and their callers) — the
//! restrictions the coroutine state machine cannot express.
//!
//! A blocking check after `DoubleAwait` and `drop_insertion` (whose synthesized
//! cleanups the rules see). The async-lowering transform relies on every rule
//! here having rejected the unsupported shapes:
//!
//! * **E0721** — `await` inside a loop: the flat loop+dispatch machine cannot
//!   re-enter a structured loop.
//! * **E0722** — `await` inside `defer` / `synchronized`, or a `try` with a
//!   `finally`: cleanup fires at scope exit and a suspension *is* an exit, so the
//!   scope would replay at every suspend. A `try (r : T = …)` resource close is a
//!   `defer`, so it is gated through that spelling; an `await` in the resource
//!   *body* is not. A bare `try`/`catch` is **not** gated: the resume function
//!   re-establishes the catch dispatch on every entry
//!   (`transforms/async-exceptions.md`).
//! * **E0723** — `async fn main`: the entry point cannot be a coroutine.
//! * **E0725** — arena allocation in an async body: the arena resets at every
//!   exit and a suspension is one, so the value would dangle across the await.
//! * **E0726** — an `async fn` with no suspension point: a single-state machine
//!   paying frame and handle overhead for nothing.
//! * **E0729** — a `spawn` or `await` result with no transport across the uniform
//!   `i64` handle ABI; the set is [`HirType::is_handle_portable`]'s, which
//!   codegen's widen / narrow round-trip also reads.
//! * **E0767** — an `async fn` body reaches an ordinary function whose own frame
//!   suspends, through any number of direct calls (a `new T(args)` constructor
//!   included): the callee's frame and the machine would share one stack. The fact
//!   is the callee body's (`axle_sema_facts::call::suspending`); a `spawn` target
//!   runs on the task's own frame and is exempt. A target the program cannot name
//!   is refused, since whether it leaves the stack is undecidable. A destructor or
//!   handle release `drop_insertion` runs at a scope exit counts as a call, which
//!   is why this check follows it.
//! * **E0769** — in any body, a task's handle leaves the frame, or dies with it
//!   unread on some path, while the task borrows a local the frame keeps
//!   (`lent_launch`).
//!
//! It also files each plain function's frame form in the decision journal
//! (`frame_form_journal`): a state machine, or a stack of its own and why.
//!
//! The walker lives in `async_rules`, the diagnostic's subject in
//! `async_callee_name`, the teardown rule in `async_cleanup`; this module derives
//! the shared facts and wires the walks.

mod async_callee_name;
mod async_cleanup;
mod async_rules;
mod frame_form_journal;
mod lent_launch;

use axle_hir::program::HirProgram;

use axle_sema_facts::call::from_hir::TraitPolicy;
use axle_sema_facts::call::suspending::{self, SuspendingFrames};
use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use axle_sema_kernel::graph::cfg::CfgError;

use crate::error::SemanticError;
use crate::hir_checks::harness;

/// Walk the program and push an error per violated async rule.
///
/// A suspension graph that cannot be built is a compiler bug, not a verdict:
/// E0767 is undecidable, so every `async fn` carries the internal error at its
/// span, and every other rule still runs, since none reads the graph.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // Rows are built, not read: `trait_dispatch_rows` is assigned after this check.
    let rows = TraitRows::of(program);
    let derived = suspending::derive(program, TraitPolicy::Expand(&rows));
    check_under(program, errors, &rows, derived);
}

/// [`check`] once the suspension fact has been derived, or has failed to be.
///
/// Separate so a test can hand it a failed derivation.
fn check_under(
    program: &HirProgram,
    errors: &mut Vec<SemanticError>,
    rows: &TraitRows,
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
        if let Some(frames) = frames.as_ref() {
            frame_form_journal::file(program, frames, f);
        }
        lent_launch::run(&launches, errors, f);
    });
}

#[cfg(test)]
mod tests;

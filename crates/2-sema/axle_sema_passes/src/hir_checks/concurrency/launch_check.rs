//! What a launch may hand across, and what its handle may outlive, in any body.
//!
//! * **E0729** — a `spawn` or `await` result with no transport across the uniform
//!   `i64` handle ABI (the set is [`HirType::is_handle_portable`]'s, which
//!   codegen's widen / narrow round-trip also reads), or a launch operand
//!   holding a `Future<T>` (`handle_transport`).
//! * **E0769** — a task's handle leaves the frame, or dies with it unread on
//!   some path, while the task borrows a local the frame keeps (`lent_launch`).
//!
//! It also files each waiting function's frame form in the decision journal
//! (`frame_form_journal`): a state machine, or a stack of its own and why.
//!
//! Runs after `drop_insertion`, whose synthesized releases the borrow rule reads.
//!
//! [`HirType::is_handle_portable`]: axle_hir_core::ty::HirType::is_handle_portable

mod frame_form_journal;
mod handle_transport;
pub(crate) mod kept_stack;
mod lent_launch;

use axle_hir::program::HirProgram;

use axle_sema_facts::call::from_hir::TraitPolicy;
use axle_sema_facts::call::suspending;
use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::error::SemanticError;
use crate::hir_checks::harness;

/// Walk the program and push an error per violated launch rule.
///
/// A suspension graph that cannot be built leaves the frame forms unfiled: no
/// verdict reads it here, and the machine clone keeps every stack without it.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // Rows are built, not read: `trait_dispatch_rows` is assigned after this check.
    let rows = TraitRows::of(program);
    let frames = suspending::derive(program, TraitPolicy::Expand(&rows)).ok();
    let ownership = OwnershipFacts::build(program);
    let launches = lent_launch::LaunchFacts::build(program, &ownership);
    harness::for_each_user_function(program, errors, |f, errors| {
        handle_transport::run(program, errors, f);
        if let Some(frames) = frames.as_ref() {
            frame_form_journal::file(program, frames, f);
        }
        lent_launch::run(&launches, errors, f);
    });
}

#[cfg(test)]
mod tests;

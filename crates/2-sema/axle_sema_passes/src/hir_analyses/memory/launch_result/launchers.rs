//! The functions that hand their caller an array of tasks they launched, each
//! resolving to a value its awaiter owns.
//!
//! Whoever awaits `start()[0]` then owns what it receives as if the `spawn` were
//! written there. A function returning one task needs no such set: the verdict on
//! what it returns is already about the value the task resolves to. For an array
//! that verdict is about the buffer, and says nothing of the tasks.
//!
//! A function qualifies when every array it returns is one
//! [`AwaitedValues::hands_over`] proves in its own body, the launchers it calls
//! included.
//!
//! Which way it errs: a doubt leaves the function out, a value nobody releases.
//! A handle that came in through a parameter or was read from a field is a doubt.
//!
//! Entry: the whole program, read-only, and the per-callee proofs. Exit: a set of
//! functions, which borrows nothing.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_kernel::dataflow;

use super::awaited::{is_handle_array, AwaitedValues};
use super::proofs::ResultProofs;

/// The launchers of `program`, under the callee verdicts of `proofs`.
///
/// Grown from none: a launcher that returns what another one launched joins once
/// that one has, and two that only call each other never do.
pub(super) fn launchers(program: &HirProgram, proofs: ResultProofs<'_>) -> HashSet<FunctionId> {
    let candidates: Vec<FunctionId> = program
        .function_ids_where(may_launch_for_its_caller)
        .collect();

    dataflow::grow_fixpoint(&candidates, |id, launchers| {
        let f = program.function(id);
        let awaited = AwaitedValues::of(
            f,
            ResultProofs {
                launchers,
                ..proofs
            },
        );
        f.returns_every(|value| awaited.hands_over(value))
    })
}

/// `true` for a body that runs in its caller and is declared to return an array of tasks. A
/// machine is itself a task: its caller awaits it, not what it returns.
fn may_launch_for_its_caller(f: &HirFunction) -> bool {
    f.holds_a_body() && !f.is_machine() && is_handle_array(&f.return_type)
}

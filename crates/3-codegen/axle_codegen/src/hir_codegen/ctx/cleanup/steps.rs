//! The cleanup chain, as one ordered list of steps.
//!
//! Two exits run it and must agree: the clean one (`return`, a tail
//! expression, the fall-through terminator) through
//! [`emit_function_exit`](crate::hir_codegen::ProgramCodegen::emit_function_exit),
//! and the unwinding one (`throw`, a post-call propagation, a rethrow). A
//! `synchronized (m) { … throw }` therefore observes the same sequence as a
//! `return` taken from the same body — and that is a property of this list, not
//! of two call sites keeping their orders equal.
//!
//! # Why the steps are data, and not four calls spelled twice
//!
//! Enumerated at each site, the two chains are two copies of one order, and
//! [`is_empty`] is a third: it must answer exactly what [`emit`] would emit,
//! because a caller uses it to tell "this unwind edge runs cleanup code" from
//! "this edge is a bare terminator". Three enumerations of one fact drift, and
//! the drift is silent — a fifth step written into [`emit`] and not into
//! [`is_empty`] makes every caller that trusted the predicate skip that step,
//! and nothing goes red.
//!
//! So a step is a row: the emission, and the emptiness test that emission
//! already makes for itself, sit beside each other. Both functions fold the same
//! slice, and a new step is one row.
//!
//! # Entry / exit invariants
//!
//! Entry: no caller has emitted the chain for this exit yet. Exit: every step
//! has emitted what it had, in the order above; [`is_empty`] answers `true`
//! exactly when [`emit`] would emit no instruction.
//!
//! A source `defer` is not a step here. `drop_insertion` schedules its body in
//! the HIR, so it interleaves LIFO with the scope's own releases; a chain step
//! could only fire it after the whole body, which is the one position that is
//! wrong.

use crate::error::CodegenError;
use crate::hir_codegen::ctx::ProgramCodegen;

/// One step of the chain, with the test that says it has nothing to do.
///
/// The two halves travel together deliberately: the test restates the condition
/// the emission checks before emitting anything, so a row carrying one and not
/// the other is the drift this module removes.
struct Step {
    emit: fn(&mut ProgramCodegen) -> Result<(), CodegenError>,
    has_nothing_to_do: fn(&ProgramCodegen) -> bool,
}

/// The chain, in order: the pending cleanups (`synchronized` unlocks and their
/// kin), then the libc buffers behind owned `AxleString` locals, then the
/// objects of the catch handlers being left, then the per-function arena
/// rewind.
const STEPS: &[Step] = &[
    Step {
        emit: emit_pending_cleanups,
        has_nothing_to_do: no_pending_cleanups,
    },
    Step {
        emit: emit_owned_ffi_strings,
        has_nothing_to_do: no_owned_ffi_strings,
    },
    Step {
        emit: emit_caught_objects,
        has_nothing_to_do: no_caught_objects,
    },
    Step {
        emit: emit_arena_rewind,
        has_nothing_to_do: no_arena_mark,
    },
];

/// Emit the whole chain, in order.
///
/// Every caller reaches it with no enclosing `try` scope on the stack: the
/// exception leaves the frame, so *every* live `catch` handler is abandoned and
/// the caught-object sweep runs at floor `0`. A throw routed to an enclosing
/// scope takes the `TryScope::receive` paths instead and sweeps against that
/// scope's floor.
pub(in crate::hir_codegen) fn emit(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    for step in STEPS {
        (step.emit)(cg)?;
    }
    Ok(())
}

/// `true` when [`emit`] would emit no instruction at all — the conjunction of
/// the per-step tests, so the two answers cannot disagree.
pub(in crate::hir_codegen) fn is_empty(cg: &ProgramCodegen) -> bool {
    STEPS.iter().all(|step| (step.has_nothing_to_do)(cg))
}

fn emit_pending_cleanups(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    cg.emit_pending_cleanups()
}

fn no_pending_cleanups(cg: &ProgramCodegen) -> bool {
    cg.current_cleanup_depth() == 0
}

fn emit_owned_ffi_strings(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    cg.emit_owned_ffi_string_frees()
}

fn no_owned_ffi_strings(cg: &ProgramCodegen) -> bool {
    cg.state.scopes.owned_ffi_strings.is_empty()
}

fn emit_caught_objects(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    cg.emit_caught_exception_frees_above_depth(0)
}

fn no_caught_objects(cg: &ProgramCodegen) -> bool {
    cg.state.scopes.caught_exception_owners.is_empty()
}

fn emit_arena_rewind(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    cg.emit_arena_rewind_if_used()
}

fn no_arena_mark(cg: &ProgramCodegen) -> bool {
    cg.state.bindings.current_fn_arena_mark.is_none()
}

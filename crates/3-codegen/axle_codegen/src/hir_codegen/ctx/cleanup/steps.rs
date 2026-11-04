//! The cleanup chain, as one ordered list of steps.
//!
//! Two function exits run it and must agree: the clean one (`return`, a tail
//! expression, the fall-through terminator) through
//! [`emit_function_exit`](crate::hir_codegen::ProgramCodegen::emit_function_exit),
//! and the unwinding one (`throw`, a post-call propagation, a rethrow). A
//! `synchronized (m) { … throw }` observes the same sequence as a `return`
//! from the same body: a property of this list, not of two call sites keeping
//! their orders equal.
//!
//! A **loop edge** (`break` / `continue`, `stmt/break_continue.rs`) is a third
//! exit. It does not consume this list — its floors are the loop's, and it owes
//! the loop's `finally` blocks before anything else — but it runs the same
//! steps in the same order afterwards, and its comment names this list as the
//! order's owner. A step added here must be emitted there in the same position.
//!
//! # Why the steps are data
//!
//! [`is_empty`] must answer exactly what [`emit`] would emit, because callers
//! use it to tell an unwind edge that runs cleanup code from a bare terminator.
//! Spelled at each site, that is three enumerations of one fact, and a step
//! added to [`emit`] and not [`is_empty`] is skipped by every caller that
//! trusted the predicate, with nothing red. So a step is a row (the emission
//! beside its emptiness test), both functions fold the same slice, and a new
//! step is one row.
//!
//! # Entry / exit invariants
//!
//! Entry: the chain has not been emitted for this exit. Exit: every step has
//! emitted what it had, in order; [`is_empty`] answers `true` exactly when
//! [`emit`] would emit no instruction.
//!
//! A source `defer` is not a step: `drop_insertion` schedules its body in the
//! HIR, interleaved LIFO with the scope's releases, and a chain step could only
//! fire it after the whole body, the one wrong position.

use crate::error::CodegenError;
use crate::hir_codegen::ctx::ProgramCodegen;

/// One step of the chain, with the test that says it has nothing to do: the
/// test restates the condition the emission checks, so the halves travel
/// together.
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
/// Every caller has no enclosing `try` scope: the exception leaves the frame,
/// so *every* live `catch` handler is abandoned and the caught-object sweep
/// runs at floor `0`. A throw routed to an enclosing scope takes the
/// `TryScope::receive` paths and sweeps against that scope's floor.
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

/// Every live handler is abandoned, so the sweep runs at floor `0`.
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

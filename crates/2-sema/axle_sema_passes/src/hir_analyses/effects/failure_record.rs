//! Which functions may carry the failure transport in their signature.
//!
//! A function that can raise returns `{ i64 tag, T }` and takes a trailing
//! failure record its caller owns, instead of leaving the raise in the runtime's
//! per-thread slot. That is only sound when every caller is a direct call the
//! program emits, so the verdict names the edges that keep a signature out of
//! the transport's reach: a native symbol the linker resolves, an `extern "C"`
//! export something outside calls, the entry point the C runtime calls, a
//! coroutine machine the reactor drives, a closure environment, a constructor
//! the allocation path calls, a destructor the runtime invokes through a
//! function pointer, and any function whose address is taken (a dispatch row, a
//! spawn target, a first-class value). Each has a caller holding no record to
//! hand over.
//!
//! Entry: `may_throw` stamped [`HirFunction::escapes`] and `address_taken` filled
//! [`HirProgram::address_taken`]. Exit: every function carries a
//! [`FailureRecord`]; a function that cannot raise is [`FailureRecord::Barred`],
//! since there is nothing to transport.
//!
//! The build's linkage is deliberately not an input: a relocatable blob (the
//! stdlib and runtime build) owns bodies a linker declares elsewhere, which is a
//! property of the build and not of the program, so codegen asks it beside this
//! verdict. Both the declaration and every call site read the same two answers.
//!
//! An un-run pass leaves every function [`FailureRecord::Barred`]: the plain
//! signature, on both sides of every call.

use axle_hir_core::verdict::{FailureRecord, FunctionAddress, HirFunctionKind};

use axle_hir::program::{HirFunction, HirProgram};

/// Stamp every function's [`FailureRecord`].
pub(crate) fn run(program: &mut HirProgram) {
    let taken = &program.address_taken;
    let verdicts: Vec<FailureRecord> = program
        .functions
        .iter()
        .map(|f| {
            RecordCandidate {
                function: f,
                address: FunctionAddress::of(f.id, taken),
            }
            .record()
        })
        .collect();
    for (f, verdict) in program.functions.iter_mut().zip(verdicts) {
        f.set_failure_record(verdict);
    }
}

/// One function and whether its address is taken: what the verdict reads.
struct RecordCandidate<'a> {
    function: &'a HirFunction,
    address: FunctionAddress,
}

impl RecordCandidate<'_> {
    /// Whether this function carries the failure transport.
    fn record(&self) -> FailureRecord {
        let f = self.function;
        // A coroutine or a closure body is entered by the runtime or through its
        // environment, never by the call lowerer that would hand it a record.
        let reachable_only_by_direct_calls = f.reachable_only_by_direct_calls(self.address)
            && !f.is_machine
            && f.machine_frame.is_none()
            && f.closure_env.is_none();
        let has_a_record_to_receive = match f.kind {
            HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. } => false,
            HirFunctionKind::Free
            | HirFunctionKind::Method { .. }
            | HirFunctionKind::StaticMethod { .. } => true,
        };
        match f.may_throw() && reachable_only_by_direct_calls && has_a_record_to_receive {
            true => FailureRecord::Admitted,
            false => FailureRecord::Barred,
        }
    }
}

#[cfg(test)]
mod tests;

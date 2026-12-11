//! The array-bounds trap every `axle_panic_oob` guard shares.
//!
//! Entry: an [`IndexGuard`] naming what is tested (an index against a length, or
//! a fault condition the caller computed) and the pair reported on failure.
//! Exit: the evidence the guarded access stands on, which is what lets its GEP
//! claim `inbounds`; a constant in-range index emits no branch at all.

use axle_common::abi::symbol;

use axle_codegen_llvm_kernel::bounds::{GuardAbort, InBounds};
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{Cond, Int};

use crate::error::CodegenError;
use crate::labels;
use crate::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::ProgramCodegen;

/// What an array-bounds guard tests before it aborts through
/// `axle_panic_oob(index, len)`.
#[derive(Clone, Copy)]
pub(crate) enum IndexGuard<'ctx> {
    /// `index` against `len`, one unsigned compare covering both bounds — a
    /// negative index sext'd to i64 is a huge unsigned value ≥ `len`. `len` is
    /// the element count: the compile-time `N` for a static / const-count
    /// array, the header `length` ([`super::length::load_dynamic_array_len`]) for a dynamic
    /// one.
    Index { index: Int<'ctx>, len: Int<'ctx> },
    /// A fault condition the caller computed (a word's span, a copy's range),
    /// reported against `index` and `len` as an element guard reports.
    Condition {
        bad: Cond<'ctx>,
        index: Int<'ctx>,
        len: Int<'ctx>,
    },
}

/// Emit the array-bounds trap every `axle_panic_oob` guard shares, and hand
/// back the evidence the access it guards stands on.
pub(crate) fn emit_bounds_trap<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    guard: IndexGuard<'ctx>,
) -> Result<InBounds<'ctx>, CodegenError> {
    let panic_fn = cg.declare_runtime(symbol::PANIC_OOB)?;
    let (index, len) = match guard {
        IndexGuard::Index { index, len } | IndexGuard::Condition { index, len, .. } => (index, len),
    };
    let abort = GuardAbort {
        panic_fn,
        args: &CallArgs::new().and(index).and(len),
    };
    let emitted = match guard {
        IndexGuard::Index { .. } => {
            cg.ir()
                .guard_index(index, len, labels::IDX_BOUNDS_GUARD, abort)?
        }
        IndexGuard::Condition { bad, .. } => {
            cg.ir()
                .guard_condition(index, bad, labels::IDX_BOUNDS_GUARD, abort)?
        }
    };
    // The abort path is cold — which is a judgement about this program, not
    // about the geometry, so the kernel hands the branch back rather than
    // deciding it.
    if let Some(br) = emitted.branch {
        branch_weights::attach(cg.md(), br, BranchProfile::RuntimeErrorGuard)?;
    }
    Ok(emitted.proof)
}

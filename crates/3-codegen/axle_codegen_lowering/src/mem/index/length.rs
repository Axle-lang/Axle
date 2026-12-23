//! How long a buffer is.
//!
//! Split from [`super::gep`], which picks the addressing shape: this module
//! answers the *other* half of one decision, and the two read the same stamped
//! [`HirLenSource`] so a guard and a GEP can never name different buffers.
//!
//! The three readings are deliberately not one. [`array_len`] serves
//! `arr.length` and may fall back to the header, because reading a length is
//! not the same risk as trusting one. [`stamped_array_len`] serves a hoisted
//! precheck and refuses an unstamped source outright, since guessing a header
//! load there reads whatever precedes the buffer. The guard that holds an index
//! inside the length is [`super::bounds_trap`]'s.

use axle_common::IntBits;
use axle_hir_core::verdict::HirLenSource;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Pointer, Value};

use super::receiver;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::mem::ObjectHeaders;
use crate::optimization::metadata::range_md;
use crate::ProgramCodegen;

/// One past the largest element count a header holds: counts are `i64` and
/// never negative.
const ARRAY_LEN_EXCLUSIVE_MAX: u64 = i64::MAX as u64;

/// Load the runtime `length` of a dynamic array `T[]` from its
/// `[ capacity | length ]` header (`base_ptr + ARRAY_LEN_OFFSET`).
///
/// The load carries no `!invariant.load`. That metadata licenses LLVM to treat
/// the word as unchanged at every point where it is dereferenceable, and the
/// allocator hands the block back before the header is written, so a
/// zero-initialising allocation lets the optimiser answer the load with the
/// allocator's zero and delete the header stores that follow. Only `!range`
/// is claimed: it describes the representation, not the history of the word.
pub(crate) fn load_dynamic_array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base_ptr: Pointer<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let len_gep = cg.ir().array_len_field(base_ptr, labels::LL_IDX_LEN_GEP)?;
    let len_loaded = cg.ir().load_at(len_gep, labels::LL_IDX_LEN_LOAD)?;
    if let Some(inst) = len_loaded.defining_load() {
        // A count is never negative, whatever buffer the header belongs to —
        // a property of the representation, so it holds wherever the load
        // moves. It is what lets the loop header's signed compare and the
        // guard's unsigned one read as the same test.
        range_md::attach_int_range(
            cg.md(),
            inst,
            IntBits::B64.bits(),
            0,
            ARRAY_LEN_EXCLUSIVE_MAX,
        )?;
    }
    Ok(downcast::expect_int(
        len_loaded,
        "dynamic array length loads as an i64",
    )?)
}

/// Lower `arr.length` ([`axle_hir::expr::HirExprKind::ArrayLen`]) to an `i64` element
/// count, from the source sema stamped on the node.
///
/// Every source but `Const` is loaded from the `[capacity | length]` header,
/// the shape every heap buffer carries. `Unknown` reaches here from nodes sema
/// synthesises after lowering (idiom rewrites, machine frame release) with the
/// default stamp.
///
/// The fallback lives here and not in the *guard* path because reading a length
/// is not the same risk as trusting one: `arr.length` on a receiver with no
/// header is already a malformed program, where a bounds guard reading the
/// wrong length silently admits an out-of-bounds access.
pub(crate) fn array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    len: &axle_hir::expr::HirArrayLen,
) -> Result<Value<'ctx>, CodegenError> {
    if let HirLenSource::Const(n) = len.len_source {
        return Ok(cg
            .ir()
            .const_exact(cg.types().int(IntBits::B64), i128::from(n))?
            .into());
    }
    let base_ptr = receiver::receiver_base_ptr(cg, &len.receiver, labels::LL_IDX_LEN_GEP)?;
    let loaded = load_dynamic_array_len(cg, base_ptr)?;
    Ok(loaded.into())
}

/// The element count of a receiver whose length source sema stamped — the
/// hoisted-precheck counterpart of the per-access guard above, reading the same
/// field so the two cannot pick different lengths for the same buffer.
///
/// [`HirLenSource::Unknown`] is a typed internal error rather than a fallback:
/// `loop_bounds_hoist` only ever hoists an access whose length it could read,
/// so reaching here unstamped means the stamp and the hoist gate have drifted.
///
/// Guessing a header load there is the failure mode this signature exists to
/// make impossible — it reads whatever precedes the buffer.
pub(crate) fn stamped_array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    len_source: axle_hir_core::verdict::HirLenSource,
) -> Result<Int<'ctx>, CodegenError> {
    match len_source {
        HirLenSource::Const(n) => Ok(cg
            .ir()
            .const_exact(cg.types().int(IntBits::B64), i128::from(n))?),
        HirLenSource::Header => {
            let base_ptr = receiver::receiver_base_ptr(cg, receiver, labels::LL_IDX_LEN_GEP)?;
            load_dynamic_array_len(cg, base_ptr)
        }
        HirLenSource::Unknown => Err(internal_err(msg::HOISTED_PRECHECK_LENGTH_UNSTAMPED)),
    }
}

#[cfg(test)]
#[path = "length_tests.rs"]
mod tests;

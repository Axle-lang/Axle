//! How long a buffer is, and the guard that holds an index inside it.
//!
//! Split from [`super::gep`], which picks the addressing shape: this module
//! answers the *other* half of one decision, and the two read the same stamped
//! `HirLenSource` so a guard and a GEP can never name different buffers.
//!
//! The three readings are deliberately not one. `array_len` serves `arr.length`
//! and may fall back to the header, because reading a length is not the same
//! risk as trusting one. `stamped_array_len` serves a hoisted precheck and
//! refuses an unstamped source outright, since guessing a header load there
//! reads whatever precedes the buffer. `emit_bounds_trap` produces the
//! evidence the `inbounds` claim rests on.

use super::receiver;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::invariant_md;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, GuardAbort, GuardLabels, InBounds};
use axle_common::limits::ARRAY_LEN_OFFSET;
use axle_hir::HirExpr;
use inkwell::values::PointerValue;

/// Load the runtime `length` of a dynamic array `T[]` from its
/// `[ capacity | length ]` header (`base_ptr + ARRAY_LEN_OFFSET`). The
/// load carries `!invariant.load`: a `malloc<T>(n)` buffer never
/// resizes, so LLVM may hoist the length fetch out of an indexing loop
/// and CSE it across accesses.
pub(in crate::hir_codegen) fn load_dynamic_array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base_ptr: PointerValue<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let len_gep = crate::hir_codegen::mem::header_slot(
        cg,
        base_ptr,
        axle_common::limits::ARRAY_HEADER_SIZE,
        ARRAY_LEN_OFFSET,
        labels::LL_IDX_LEN_GEP,
    )?;
    let len_loaded = cg.ir().load_at(len_gep, labels::LL_IDX_LEN_LOAD)?;
    invariant_md::attach_to_load_value(cg.context, len_loaded)?;
    Ok(expect_int(
        len_loaded,
        "dynamic array length loads as an i64",
    )?)
}

/// Lower `arr.length` ([`axle_hir::HirExprKind::ArrayLen`]) to an `i64` element
/// count, from the source sema stamped on the node.
///
/// A length that is not stamped is loaded from the `[capacity | length]`
/// header — the shape every heap buffer carries, and what an unstamped node
/// (a pre-field `stdlib_meta.bin` blob) would have produced before the stamp
/// existed. The fallback is here and not in the *guard* path because reading a
/// length is not the same risk as trusting one: `arr.length` on a receiver with
/// no header is already a malformed program, where a bounds guard reading the
/// wrong length silently admits an out-of-bounds access.
pub(in crate::hir_codegen) fn array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    len: &axle_hir::HirArrayLen,
) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
    if let axle_hir::HirLenSource::Const(n) = len.len_source {
        return Ok(cg
            .ir()
            .const_exact(cg.context.i64_type(), i128::from(n))?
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
/// Guessing a header load there is the failure mode this signature exists to
/// make impossible — it reads whatever precedes the buffer.
pub(in crate::hir_codegen) fn stamped_array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    len_source: axle_hir::HirLenSource,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    match len_source {
        axle_hir::HirLenSource::Const(n) => {
            Ok(cg.ir().const_exact(cg.context.i64_type(), i128::from(n))?)
        }
        axle_hir::HirLenSource::Header => {
            let base_ptr = receiver::receiver_base_ptr(cg, receiver, labels::LL_IDX_LEN_GEP)?;
            load_dynamic_array_len(cg, base_ptr)
        }
        axle_hir::HirLenSource::Unknown => {
            Err(internal_err(msg::HOISTED_PRECHECK_LENGTH_UNSTAMPED))
        }
    }
}

/// Emit the array-bounds trap shared by every `arr[i]` guard:
/// `icmp uge idx, len → axle_panic_oob(idx, len)`. One unsigned
/// compare covers both bounds — a negative index sext'd to i64 becomes
/// a huge unsigned value ≥ len, a too-large positive one is caught
/// directly — and aborts naming the offending values. `len_v` is the
/// element count: the compile-time `N` for a static / const-count
/// array, the header `length` ([`load_dynamic_array_len`]) for a
/// runtime-length dynamic one.
pub(in crate::hir_codegen) fn emit_bounds_trap<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    idx_i64: inkwell::values::IntValue<'ctx>,
    len_v: inkwell::values::IntValue<'ctx>,
) -> Result<InBounds<'ctx>, CodegenError> {
    let panic_ty = cg.context.void_type().fn_type(
        &[cg.context.i64_type().into(), cg.context.i64_type().into()],
        false,
    );
    let panic_fn = cg.declare_runtime_fn(axle_common::abi::symbol::PANIC_OOB, panic_ty)?;
    let (proof, br) = cg.ir().guard_index(
        idx_i64,
        len_v,
        GuardLabels {
            compare: labels::LL_IDX_BOUNDS_CMP,
            abort_block: labels::LL_IDX_BOUNDS_PANIC,
            ok_block: labels::LL_IDX_BOUNDS_OK,
            abort_call: labels::LL_IDX_BOUNDS_CALL,
        },
        GuardAbort {
            panic_fn,
            args: &[idx_i64.into(), len_v.into()],
        },
    )?;
    // The abort path is cold — which is a judgement about this program, not
    // about the geometry, so the kernel hands the branch back rather than
    // deciding it.
    if let Some(br) = br {
        branch_weights::attach(cg.context, br, BranchProfile::RuntimeErrorGuard)?;
    }
    Ok(proof)
}

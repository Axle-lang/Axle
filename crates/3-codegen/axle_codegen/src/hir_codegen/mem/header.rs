//! The header a buffer carries immediately before its payload.
//!
//! Two buffer shapes carry one, and both are addressed here: a dynamic array's
//! `[ capacity | length ]` pair (`ARRAY_*_OFFSET`, 16 bytes) and a string's
//! tagged `i64` length (`STRING_HEADER_SIZE`, 8). The readers are spread across
//! allocation, teardown, the bounds guard, `arr.length`, array concat / repeat
//! and the string builtins — which is why the arithmetic lives in a module of
//! its own rather than beside any one of them.
//!
//! Nothing here decides anything: it names a slot the caller already knows the
//! buffer has, and hands back the [`Addr`] the kernel checked.

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::Addr;
use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_HEADER_SIZE};
use inkwell::types::BasicType;
use inkwell::values::PointerValue;

/// The header slot `offset` bytes back from the user-visible pointer.
///
/// `header_bytes` is the width the caller's buffer shape declares, and the
/// kernel checks the slot against it. Passing it rather than assuming the
/// widest is the point: an array's header is 16 bytes and a string's is 8, so a
/// single assumed width would accept a `-16` on a string and read the eight
/// bytes before its allocation.
///
/// # Errors
/// [`CodegenError`] when the slot is not inside the declared header — the
/// kernel's refusal, propagated.
pub(in crate::hir_codegen) fn header_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
    header_bytes: u64,
    offset: i64,
    label: &str,
) -> Result<Addr<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type().as_basic_type_enum();
    // Every slot a header holds is an `i64` — the array's capacity and length,
    // the string's tagged length — so the address says so, and no reader
    // restates a width the slot might not have.
    Ok(cg
        .ir()
        .header_slot(user_ptr, header_bytes, offset, i64_ty, label)?)
}

/// Recover the libc allocation base of a dynamic-array buffer from its
/// user-visible pointer: the capacity slot at `ARRAY_CAP_OFFSET` is the start
/// of the allocation. Used by the `Free` / `FreeArray` lowerings.
///
/// # Errors
/// Propagates [`header_slot`]'s.
pub(in crate::hir_codegen) fn dynamic_array_alloc_base<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    // The capacity slot's address *is* the allocation base, but what is wanted
    // here is the pointer `free` / `realloc` take, not a slot to read — the two
    // coincide in the arithmetic and not in what they are for, so the `i64` the
    // slot holds is dropped rather than carried into a deallocator's argument.
    Ok(header_slot(
        cg,
        user_ptr,
        ARRAY_HEADER_SIZE,
        ARRAY_CAP_OFFSET,
        labels::LL_ARR_HDR_BASE_GEP,
    )?
    .ptr())
}

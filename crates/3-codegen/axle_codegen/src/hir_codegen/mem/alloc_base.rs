//! Recovering a dynamic array's libc allocation base from its payload pointer.
//!
//! The header slots themselves belong to the kernel — `array_len_field`,
//! `array_cap_field` and `string_len_field` take their offset and their width
//! from the one `axle_common::limits` block that states the two together, so no
//! lowering site names either. What is left here is the one reading that is not
//! a slot: the capacity field's *address* is the byte `free` and `realloc`
//! take, and asking for it as a slot would hand a deallocator a width it has no
//! use for.

use inkwell::values::PointerValue;

use axle_codegen_kernel::ir::Addr;

use crate::error::CodegenError;
use crate::hir_codegen::mem::ObjectHeaders;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The libc allocation base of a dynamic-array buffer, from its user-visible
/// pointer. Used by the `Free` / `FreeArray` lowerings.
///
/// The capacity slot's address *is* that base — the two coincide in the
/// arithmetic and not in what they are for, which is why the [`Addr`]'s width
/// is dropped here rather than carried into a deallocator's argument.
///
/// # Errors
/// Propagates the kernel door's, which the layout constants make unreachable.
pub(in crate::hir_codegen) fn dynamic_array_alloc_base<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let base: Addr<'ctx> = cg
        .ir()
        .array_cap_field(user_ptr, labels::LL_ARR_HDR_BASE_GEP)?;
    Ok(base.ptr())
}

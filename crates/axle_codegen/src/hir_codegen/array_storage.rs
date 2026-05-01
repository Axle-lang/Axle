//! Array-element storage widening at the memory boundary.
//!
//! Some HIR scalar types are stored in arrays under a wider LLVM
//! type than they use as SSA values. The only case today is `Bool`:
//! stored as `i8` (so LLVM's loop vectoriser emits `<N x i8>` stores
//! / `memcpy` / `memset` cleanly), used as `i1` in SSA so branches
//! and selects keep their predicate shape. The mapping itself lives
//! on [`super::types::HirTypeMapper::array_elem_storage_type`].
//!
//! [`narrow_to_hir`] runs after a load (`storage → SSA`); [`widen_to_storage`]
//! runs before a store (`SSA → storage`). Both are no-ops when the
//! HIR type and its storage type already match.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::HirType;
use inkwell::values::BasicValueEnum;

/// Convert a value loaded from an array slot back to its HIR shape.
/// Currently a `trunc i8 → i1` for `Bool`; pass-through otherwise.
pub(crate) fn narrow_to_hir<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if !matches!(target, HirType::Bool) {
        return Ok(v);
    }
    let i = v.into_int_value();
    if i.get_type().get_bit_width() == 1 {
        return Ok(v);
    }
    let i1_ty = cg.context.bool_type();
    Ok(cg
        .mcg
        .builder
        .build_int_truncate(i, i1_ty, labels::LL_TRUNC)?
        .into())
}

/// Reverse of [`narrow_to_hir`]: widen an SSA value to the array's
/// storage shape before a `store`. `Bool` widens i1 → i8 via `zext`;
/// other types pass through.
pub(crate) fn widen_to_storage<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    elem_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if !matches!(elem_ty, HirType::Bool) {
        return Ok(v);
    }
    let i = v.into_int_value();
    let i8_ty = cg.context.i8_type();
    if i.get_type() == i8_ty {
        return Ok(v);
    }
    Ok(cg
        .mcg
        .builder
        .build_int_z_extend(i, i8_ty, labels::LL_ZEXT)?
        .into())
}

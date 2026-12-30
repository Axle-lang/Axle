//! `sizeof<T>()` / `offsetof(T, field)`: the target's own answer, as an `i64`
//! constant.
//!
//! Pipeline role: lowers `HirExprKind::LayoutQuery`. Entry: a query naming a
//! type sema already ruled measurable (E0752 refuses the rest). Exit: a
//! constant; no instruction is emitted.
//!
//! # Why the number is computed here and not in sema
//!
//! LLVM lays the struct out from the module's pinned datalayout, and that layout
//! *is* the answer. A second computation in sema would be a table to keep in
//! step with the thing that decides, and once the two drifted the program would
//! get a plausible number for the wrong byte with no diagnostic. So sema decides
//! **which** types may be measured (is this layout promised to anything outside
//! the program?) and the measurement is read off the target.

use axle_common::IntBits;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirLayoutQuery;

use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// Lowers a layout query to its `i64` constant.
pub(crate) fn lower<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    q: &HirLayoutQuery,
) -> Result<Value<'ctx>, CodegenError> {
    let bytes = match q.field {
        None => size_of(cg, &q.ty)?,
        Some(index) => offset_of(cg, &q.ty, index)?,
    };
    Ok(cg
        .types()
        .int(IntBits::B64)
        .const_bits(bytes, SignFill::Zeroed)
        .into())
}

/// Byte size of `ty` on this target.
fn size_of(cg: &ProgramCodegen<'_, '_>, ty: &HirType) -> Result<u64, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    Ok(cg.abi_layout().abi_size(llvm_ty))
}

/// Byte offset of the field `ty` declares at `index`.
///
/// The declaration index is translated to the physical slot through
/// `phys_field_index`, as every field *read* is. The declared index would be
/// right only while no type is permuted and silently wrong for the first that
/// is; a measurement and a read of one field must agree on where it went.
fn offset_of(
    cg: &ProgramCodegen<'_, '_>,
    ty: &HirType,
    index: FieldIndex,
) -> Result<u64, CodegenError> {
    let HirType::User(id) = ty else {
        return Err(internal_err(msg::layout_query_field_of_non_record()));
    };
    let slot = cg.phys_field_index(*id, index);
    let st = cg
        .mcg
        .type_mapper
        .user_type(*id)
        .ok_or_else(|| internal_err(msg::unresolved_user_type(*id)))?;
    cg.abi_layout()
        .offset_of_element(st, slot)
        .ok_or_else(|| internal_err(msg::layout_query_slot_out_of_range(*id, slot)))
}

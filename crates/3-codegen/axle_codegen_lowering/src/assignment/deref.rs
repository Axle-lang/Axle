//! `*operand` as an rvalue: a byte-aligned load through a pointer.
//!
//! Entry: a pointer-typed operand (sema's dereference gate guarantees it).
//! Exit: the loaded value, with no alias tag since nothing proves the
//! pointee's alignment or provenance.

use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::ir::Value;

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::ProgramCodegen;

/// Lowers the rvalue `*operand` as a byte-aligned load through the pointer.
pub(crate) fn deref<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    // Sema's `pointer_ops::dereference` gate guarantees a pointer operand.
    let ptr = cg
        .lower_expr(operand)?
        .as_pointer()
        .ok_or_else(|| internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER))?;
    let ty = cg.mcg.type_mapper.map(result_ty)?;
    // `p` is program-computed, so nothing proves natural alignment for the
    // pointee, nor an alias tag (`tbaa::AliasTag`).
    cg.ir()
        .load_unaligned(ty, ptr, labels::LL_DEREF)
        .map_err(Into::into)
}

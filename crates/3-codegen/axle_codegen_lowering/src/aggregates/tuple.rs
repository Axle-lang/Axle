//! `(a, b, c)` tuple literal lowering — alloca, populate, load —
//! plus `tuple.N` element reads via `extractvalue`.

use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;

use crate::error::{msg, CodegenError};
use crate::labels;
use crate::ProgramCodegen;

pub(crate) fn tuple_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    tuple_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(tuple_ty)?;
    let alloca = cg.entry_slot(llvm_ty, labels::LL_TUPLE_ALLOCA)?;
    let struct_ty = downcast::expect_struct_type(llvm_ty, msg::TUPLE_LOWERS_TO_A_STRUCT)?;
    for (i, e) in elements.iter().enumerate() {
        let v = cg.lower_expr(e)?;
        let gep = cg.ir().struct_gep(
            struct_ty,
            alloca.ptr(),
            i as u32,
            &labels::ll_tuple_field(i),
        )?;
        cg.ir().store_at(gep, v)?;
    }
    cg.ir()
        .load_at(alloca, labels::LL_TUPLE_LOAD)
        .map_err(Into::into)
}

/// `tuple.N` — read element `index` out of a tuple value.
///
/// Sema has already proven `base` has a `HirType::Tuple` whose
/// arity covers `index`, so the LLVM aggregate is a struct value
/// and `extractvalue` is unconditional — no GEP, no bounds branch.
pub(crate) fn tuple_access<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base: &HirExpr,
    index: FieldIndex,
) -> Result<Value<'ctx>, CodegenError> {
    let agg = downcast::expect_struct(
        cg.lower_expr(base)?,
        "tuple element access base lowers to a struct value",
    )?;
    cg.ir()
        .extract_field(agg, u32::from(index), labels::LL_TUPLE_EXTRACT)
        .map_err(Into::into)
}

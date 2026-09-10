//! `(a, b, c)` tuple literal lowering — alloca, populate, load —
//! plus `tuple.N` element reads via `extractvalue`.

use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::{expect_struct, expect_struct_type};
use axle_hir::{HirExpr, HirType};

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

pub(in crate::hir_codegen) fn tuple_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    tuple_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(tuple_ty)?;
    let alloca = cg.entry_slot(llvm_ty, labels::LL_TUPLE_ALLOCA)?;
    let struct_ty = expect_struct_type(llvm_ty, "a tuple type lowers to a struct")?;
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
pub(in crate::hir_codegen) fn tuple_access<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base: &HirExpr,
    index: u32,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let agg = expect_struct(
        cg.lower_expr(base)?,
        "tuple element access base lowers to a struct value",
    )?;
    cg.ir()
        .extract_value(agg, index, labels::LL_TUPLE_EXTRACT)
        .map_err(Into::into)
}

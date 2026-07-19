//! `[a, b, c]` literal lowering — alloca + slot-by-slot store.

use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_array_type;

/// Lower an `[a, b, c]` array literal: alloca the `[N x T]`, store each
/// element into its slot, and load the aggregate back as the value.
/// `Bool` elements widen to their `i8` storage shape before the store.
pub(in crate::hir_codegen) fn array_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(array_ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, labels::LL_ARRAY_ALLOCA)?;

    let arr_ty = expect_array_type(llvm_ty, "an array literal lowers to an [N x T] array")?;
    // Sema derives an `[a, b, c]` literal's `Static(N)` from its element
    // count, so `array_ty`'s stamped `N` equals `elements.len()`. The
    // `[0, i]` GEP + store below rely on that equality for in-bounds
    // addressing; assert it in debug builds as defence in depth.
    debug_assert_eq!(
        arr_ty.len() as usize,
        elements.len(),
        "array literal element count must match the stamped [N x T] length",
    );
    let elem_hir = array_ty.array_element();
    let i32_ty = cg.context.i32_type();
    for (i, e) in elements.iter().enumerate() {
        let v_raw = cg.lower_expr(e)?;
        let v = match elem_hir {
            Some(et) => crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, et)?,
            None => v_raw,
        };
        let idx0 = i32_ty.const_int(0, false);
        let idx_i = i32_ty.const_int(i as u64, false);
        // SAFETY: `i` ranges over `0..elements.len()`, and sema guarantees
        // the stamped array type is `[elements.len() x T]` (asserted above),
        // so the alloca is `[N x T]` with `N == elements.len()` and the
        // `[0, i]` GEP addresses an in-bounds slot of the array.
        let gep = unsafe {
            cg.ir().gep_in_bounds(
                arr_ty.as_basic_type_enum(),
                alloca,
                &[idx0, idx_i],
                &labels::ll_array_elem(i),
            )?
        };
        cg.ir().store(gep, v)?;
    }
    cg.ir()
        .load(llvm_ty, alloca, labels::LL_ARR_LOAD)
        .map_err(Into::into)
}

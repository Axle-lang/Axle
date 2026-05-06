//! `malloc<T>(count)` — typed-count array allocation on the heap.
//!
//! Sema rejects literal-non-positive counts. Runtime counts pass
//! straight through to LLVM `build_array_malloc` ; `malloc(0)` is
//! platform-dependent and a negative `count` underflows to a
//! huge size. An opt-in runtime check would need a sema flag.

use super::super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::values::BasicValueEnum;

/// `malloc<T>(count)` — array allocation on the heap via LLVM's
/// `@malloc(sizeof(T) * count)` lowering. Must use
/// `build_array_malloc` (not `build_array_alloca`, which would
/// place the buffer in the current stack frame and guarantee a
/// use-after-free once the caller returned). Routes through the
/// same `@malloc` declaration the single-element `HeapAlloc` path
/// uses, so the buffer survives the function that asked for it.
pub(in crate::hir_codegen) fn malloc_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let count_v = cg.lower_expr(count)?.into_int_value();
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    cg.mcg
        .builder
        .build_array_malloc(elem_ty, count_v, labels::LL_MALLOC_ARR)
        .map(|p| p.into())
        .map_err(Into::into)
}

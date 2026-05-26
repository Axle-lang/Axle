//! `malloc<T>(count)` — typed-count array allocation on the heap.
//!
//! Sema rejects literal-non-positive counts. Dynamic counts pass
//! through a runtime guard (`count > 0`) before reaching
//! `build_array_malloc`; `malloc(0)` is platform-dependent and a
//! negative `count` underflows to a huge size on the unsigned-mul
//! path inside LLVM, so the guard turns "garbage allocation +
//! eventual segfault on access" into a clean abort at the
//! offending call site.
//!
//! The guard is elided when sema's
//! `axle_sema::hir_builder::analysis::alloc_routing` stamps
//! [`MallocRuntimeCheck::None`] on the call site — sema already
//! rejects literal-zero/negative, so a literal positive `count`
//! propagates a `None` runtime check and codegen emits the bare
//! `build_array_malloc`. Dynamic counts carry
//! [`MallocRuntimeCheck::RequireNonZero`] and codegen emits the
//! guard.

use super::super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{HirExpr, HirType, MallocRuntimeCheck};
use inkwell::values::BasicValueEnum;
use inkwell::IntPredicate;

/// `malloc<T>(count)` — array allocation on the heap via LLVM's
/// `@malloc(sizeof(T) * count)` lowering. Must use
/// `build_array_malloc` (not `build_array_alloca`, which would
/// place the buffer in the current stack frame and guarantee a
/// use-after-free once the caller returned). Routes through the
/// same `@malloc` declaration the single-element `HeapAlloc` path
/// uses, so the buffer survives the function that asked for it.
///
/// Emits a runtime `count > 0` guard when sema stamped
/// `MallocRuntimeCheck::RequireNonZero` — see module docs.
pub(in crate::hir_codegen) fn malloc_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
    runtime_check: MallocRuntimeCheck,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let count_v = cg.lower_expr(count)?.into_int_value();
    if matches!(runtime_check, MallocRuntimeCheck::RequireNonZero) {
        emit_array_size_guard(cg, count_v)?;
    }
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    cg.mcg
        .builder
        .build_array_malloc(elem_ty, count_v, labels::LL_MALLOC_ARR)
        .map(|p| p.into())
        .map_err(Into::into)
}

/// Emit `if (count <= 0) { axle_panic_msg(...); unreachable; }`
/// and leave the builder positioned in the `ok` continuation block
/// so the caller can keep emitting the malloc.
///
/// The shared `emit_runtime_guard` helper owns the panic_bb /
/// ok_bb / cond_branch / position_at_end dance — this site only
/// builds the `count <= 0` condition.
fn emit_array_size_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count_v: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    use super::super::runtime_call::emit_runtime_guard;

    let zero = count_v.get_type().const_zero();
    let bad = cg.mcg.builder.build_int_compare(
        IntPredicate::SLE,
        count_v,
        zero,
        labels::LL_ARR_SIZE_CMP,
    )?;
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_ARR_SIZE_PANIC,
        labels::LL_ARR_SIZE_OK,
        labels::LL_ARR_SIZE_ABORT,
        "array allocation: count must be > 0",
    )
}

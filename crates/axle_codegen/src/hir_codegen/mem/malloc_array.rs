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
//! The guard is elided when `count` is a non-negative integer
//! literal — sema already rejects literal-zero/negative, so a
//! literal `count` reaching codegen is statically `> 0` and
//! emitting the check would be dead IR (LLVM DCE handles it at
//! `-O1+` but the IR snapshot tests are clearer if we don't emit
//! it in the first place).

use super::super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{HirExpr, HirExprKind, HirType};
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
/// Emits a runtime `count > 0` guard in front of the malloc when
/// the count isn't statically known positive — see module docs.
pub(in crate::hir_codegen) fn malloc_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let count_v = cg.lower_expr(count)?.into_int_value();
    if !count_is_provably_positive(count) {
        emit_array_size_guard(cg, count_v)?;
    }
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    cg.mcg
        .builder
        .build_array_malloc(elem_ty, count_v, labels::LL_MALLOC_ARR)
        .map(|p| p.into())
        .map_err(Into::into)
}

/// `true` when sema can already prove `count > 0` at compile
/// time — the literal-positive path. Conservative: anything
/// non-literal returns `false` so the runtime guard fires.
fn count_is_provably_positive(count: &HirExpr) -> bool {
    matches!(&count.kind, HirExprKind::IntLiteral(n) if *n > 0)
}

/// Emit `if (count <= 0) { axle_panic_msg(...); unreachable; }`
/// and leave the builder positioned in the `ok` continuation block
/// so the caller can keep emitting the malloc.
///
/// The shared `emit_runtime_guard` helper (audit Phase G) owns the
/// panic_bb / ok_bb / cond_branch / position_at_end dance — this
/// site only builds the `count <= 0` condition.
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

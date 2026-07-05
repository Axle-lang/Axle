//! `T[count]` / `T[count](value)` orchestrator — dispatches on the
//! sema-stamped [`HirAllocStrategy`] to the matching emission path.
//!
//! The tier decision (stack / calloc / malloc / huge-alloc) is made in
//! sema by `axle_sema::hir_analyses::alloc_routing`; codegen matches the
//! stamped variant and emits the corresponding LLVM IR sequence.

use axle_hir::{HirAllocStrategy, HirExpr};
use inkwell::values::BasicValueEnum;

use super::alloc::{malloc_array_buffer, try_calloc_buffer, try_stack_alloc_buffer};
use super::fill::fill_heap_buffer_with;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;

/// `T[count]` / `T[count](value)` lowering. Reads the
/// sema-finalised `strategy` and routes to the matching emitter.
///
/// `uninit_ok = true` means sema has proved the fresh buffer is
/// overwritten in full before any read; the fill is skipped.
///
/// `fill_byte` is the sema-stamped byte-replicable fill: `Some(b)` ⇒ a
/// single `memset` of `b`, `None` ⇒ the open-coded element loop over
/// `value`. Read off the HIR node rather than re-classified from the
/// lowered value, so the byte-replicability decision lives once in
/// `alloc_routing` (CONV-001).
pub(in crate::hir_codegen) fn array_repeat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    count: &HirExpr,
    uninit_ok: bool,
    strategy: HirAllocStrategy,
    fill_byte: Option<u8>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&value.ty)?;
    let count_v = cg.lower_int(count)?;

    // `uninit_ok` always short-circuits to a raw malloc/huge_alloc: the
    // user's loop is the real initialiser, no fill needed. The fill
    // `value` is never lowered nor widened on this path — sema's
    // `uninit_alloc` pass only flips `uninit_ok` when `value` is a
    // zero-byte literal (side-effect-free) and the buffer is provably
    // overwritten in full before any read, so dropping its evaluation is
    // iso-semantic. The tier is the sema-stamped one (`HugeAlloc` ⇒
    // huge, otherwise libc).
    if uninit_ok {
        let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v, strategy)?;
        return Ok(buffer.into());
    }

    // Fill value: lowered + widened to storage only on the paths that
    // actually consume it (every non-`uninit_ok` arm does).
    let v_raw = cg.lower_expr(value)?;
    let v = crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;

    // Materialise the sema-stamped fill byte (if any) as an `i8`
    // constant. `StackAlloca` and the memset arm of the malloc path
    // consume it; the loop arm consumes `v` when it is `None`.
    let fill_byte_v = fill_byte.map(|b| cg.context.i8_type().const_int(b as u64, false));

    match strategy {
        HirAllocStrategy::StackAlloca => {
            // Sema only stamps `StackAlloca` when the fill is
            // byte-replicable, so `fill_byte` is `Some` here; the error is
            // an internal-invariant guard, never a user-reachable path.
            let byte = fill_byte_v
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL))?;
            let is_zero_fill = fill_byte == Some(0);
            let buffer = try_stack_alloc_buffer(cg, elem_storage_ty, count_v, byte, is_zero_fill)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcCalloc | HirAllocStrategy::HugeCalloc => {
            // The calloc tier is read off the stamped variant, not
            // re-derived from a recomputed size: a `HugeCalloc` buffer
            // is freed by `__axle_runtime_huge_free`, a `LibcCalloc`
            // buffer by `libc::free`, so the alloc must match (CONV-001).
            let buffer = try_calloc_buffer(cg, elem_storage_ty, count_v, strategy)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_CALLOC_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcMalloc | HirAllocStrategy::HugeAlloc => {
            // Same reasoning as the calloc arm: transcribe the stamped
            // malloc tier (`HugeAlloc` ⇒ huge, freed by munmap;
            // `LibcMalloc` ⇒ libc, freed by `libc::free`).
            let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v, strategy)?;
            fill_heap_buffer_with(cg, buffer, elem_storage_ty, count_v, v, fill_byte_v)?;
            Ok(buffer.into())
        }
        // ArrayRepeat does not produce SharedAlloc / ArenaBump /
        // StdlibFfiHandle today — sema would never stamp those on a
        // T[count] expression. Treat them as internal errors so a
        // regression is caught loudly rather than silently producing
        // the wrong tier.
        HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => {
            Err(internal_err(msg::ARRAY_REPEAT_UNEXPECTED_STRATEGY))
        }
    }
}

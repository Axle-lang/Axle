//! `T[count]` / `T[count](value)` orchestrator — dispatches on the
//! sema-stamped [`HirAllocStrategy`] to the matching emission path.
//!
//! The tier decision (stack / calloc / malloc / huge-alloc) is made in
//! sema by `axle_sema::hir_analyses::alloc_routing`; codegen matches the
//! stamped variant and emits the corresponding LLVM IR sequence.

use axle_hir::{HirAllocStrategy, HirExpr};
use inkwell::values::BasicValueEnum;

use super::alloc::{malloc_array_buffer, try_calloc_buffer, try_stack_alloc_buffer, HugeChoice};
use super::fill::{byte_replicable_fill_byte, fill_heap_buffer_with};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;

/// `T[count]` / `T[count](value)` lowering. Reads the
/// sema-finalised `strategy` and routes to the matching emitter.
///
/// `uninit_ok = true` means sema has proved the fresh buffer is
/// overwritten in full before any read; the fill is skipped.
pub(in crate::hir_codegen) fn array_repeat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    count: &HirExpr,
    uninit_ok: bool,
    strategy: HirAllocStrategy,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&value.ty)?;
    let count_v = cg.lower_expr(count)?.into_int_value();

    // `uninit_ok` always short-circuits to a raw malloc/huge_alloc: the
    // user's loop is the real initialiser, no fill needed. The fill
    // `value` is never lowered nor widened on this path — sema's
    // `uninit_alloc` pass only flips `uninit_ok` when `value` is a
    // zero-byte literal (side-effect-free) and the buffer is provably
    // overwritten in full before any read, so dropping its evaluation is
    // iso-semantic. The tier is the sema-stamped one (`HugeAlloc` ⇒
    // huge, otherwise libc).
    if uninit_ok {
        let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v, malloc_tier(strategy))?;
        return Ok(buffer.into());
    }

    // Fill value: lowered + widened to storage only on the paths that
    // actually consume it (every non-`uninit_ok` arm does).
    let v_raw = cg.lower_expr(value)?;
    let v = crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;

    match strategy {
        HirAllocStrategy::StackAlloca => {
            let byte = byte_replicable_fill_byte(cg, v)
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL))?;
            let is_zero_fill = byte
                .get_zero_extended_constant()
                .map(|b| b == 0)
                .unwrap_or(false);
            let buffer = try_stack_alloc_buffer(cg, elem_storage_ty, count_v, byte, is_zero_fill)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcCalloc | HirAllocStrategy::HugeCalloc => {
            // The calloc tier is read off the stamped variant, not
            // re-derived from a recomputed size: a `HugeCalloc` buffer
            // is freed by `__axle_runtime_huge_free`, a `LibcCalloc`
            // buffer by `libc::free`, so the alloc must match (CONV-001).
            let tier = calloc_tier(strategy);
            let buffer = try_calloc_buffer(cg, elem_storage_ty, count_v, tier)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_CALLOC_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcMalloc | HirAllocStrategy::HugeAlloc => {
            // Same reasoning as the calloc arm: transcribe the stamped
            // malloc tier (`HugeAlloc` ⇒ huge, freed by munmap;
            // `LibcMalloc` ⇒ libc, freed by `libc::free`).
            let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v, malloc_tier(strategy))?;
            let fill_byte = byte_replicable_fill_byte(cg, v);
            fill_heap_buffer_with(cg, buffer, elem_storage_ty, count_v, v, fill_byte)?;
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

/// Map a stamped malloc-family [`HirAllocStrategy`] to the allocator
/// tier codegen must emit. Enumerated (no wildcard) so a new strategy
/// variant forces an explicit decision rather than defaulting to libc
/// and risking a deallocator mismatch with the paired scope-exit free.
fn malloc_tier(strategy: HirAllocStrategy) -> HugeChoice {
    match strategy {
        HirAllocStrategy::HugeAlloc => HugeChoice::Huge,
        HirAllocStrategy::LibcMalloc
        | HirAllocStrategy::LibcCalloc
        | HirAllocStrategy::HugeCalloc
        | HirAllocStrategy::StackAlloca
        | HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => HugeChoice::Libc,
    }
}

/// Map a stamped calloc-family [`HirAllocStrategy`] to the allocator
/// tier. `HugeCalloc` ⇒ huge calloc; every other variant collapses to
/// libc calloc (the calloc arm is only reached with `HugeCalloc` /
/// `LibcCalloc`, but the match stays exhaustive so a new tier is a
/// compile error here, not a silent libc default).
fn calloc_tier(strategy: HirAllocStrategy) -> HugeChoice {
    match strategy {
        HirAllocStrategy::HugeCalloc => HugeChoice::Huge,
        HirAllocStrategy::LibcCalloc
        | HirAllocStrategy::LibcMalloc
        | HirAllocStrategy::HugeAlloc
        | HirAllocStrategy::StackAlloca
        | HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => HugeChoice::Libc,
    }
}

//! `T[count]` / `T[count](value)` orchestrator — dispatches on the
//! sema-stamped [`HirAllocStrategy`] to the matching emission path.
//!
//! The tier decision (stack / calloc / malloc / huge-alloc) is made in
//! sema by `axle_sema::hir_analyses::alloc_routing`; codegen matches the
//! stamped variant and emits the corresponding LLVM IR sequence.

use axle_hir::{HirAllocStrategy, HirExpr, MallocRuntimeCheck};
use inkwell::values::BasicValueEnum;

use super::alloc::{malloc_array_buffer, try_calloc_buffer, try_stack_alloc_buffer};
use super::fill::fill_heap_buffer_with;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::read;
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
    headered: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // A `headered` store into a dynamic `T[]` slot lays out the
    // `[capacity|length]` header exactly like `malloc<T>(n)` and returns
    // the user pointer past it — so the slot's bounds-check (`ptr - 8`)
    // and free (`ptr - 16`) address the real allocation.
    if headered {
        return array_repeat_headered(cg, value, count, uninit_ok, strategy, fill_byte);
    }
    // The element type is `value.ty` — the fill value's type *before*
    // storage widening, which is exactly what sema's `decide_array_repeat`
    // sized the tier with, so every byte extent below reads the same
    // `storage_size_bytes` sema routed on (CONV-001).
    let elem = &value.ty;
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
        let buffer = malloc_array_buffer(cg, elem, count_v, strategy)?;
        return Ok(buffer.into());
    }

    // Fill value: lowered + widened to storage only on the paths that
    // actually consume it (every non-`uninit_ok` arm does).
    let v_raw = cg.lower_expr(value)?;
    let v = crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;

    // Materialise the sema-stamped fill byte (if any) as an `i8`
    // constant. `StackAlloca` and the memset arm of the malloc path
    // consume it; the loop arm consumes `v` when it is `None`.
    let fill_byte_v = fill_byte
        .map(|b| cg.ir().const_exact(cg.context.i8_type(), i128::from(b)))
        .transpose()?;

    match strategy {
        HirAllocStrategy::StackAlloca => {
            // Sema only stamps `StackAlloca` when the fill is
            // byte-replicable, so `fill_byte` is `Some` here; the error is
            // an internal-invariant guard, never a user-reachable path.
            let byte = fill_byte_v
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL))?;
            let buffer = try_stack_alloc_buffer(cg, elem, count_v, byte)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcCalloc | HirAllocStrategy::HugeCalloc => {
            // The calloc tier is read off the stamped variant, not
            // re-derived from a recomputed size: a `HugeCalloc` buffer
            // is freed by `__axle_runtime_huge_free`, a `LibcCalloc`
            // buffer by `libc::free`, so the alloc must match (CONV-001).
            let buffer = try_calloc_buffer(cg, elem, count_v, strategy)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_CALLOC_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcMalloc | HirAllocStrategy::HugeAlloc => {
            // Same reasoning as the calloc arm: transcribe the stamped
            // malloc tier (`HugeAlloc` ⇒ huge, freed by munmap;
            // `LibcMalloc` ⇒ libc, freed by `libc::free`).
            let buffer = malloc_array_buffer(cg, elem, count_v, strategy)?;
            fill_heap_buffer_with(cg, buffer, elem, count_v, v, fill_byte_v)?;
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

/// `T[N]` / `T[N](v)` that flows into a dynamic `T[]` slot: allocate a
/// header-bearing buffer through the shared `malloc<T>(n)` path (so the
/// `[capacity|length]` header and the user-pointer offset are laid out
/// in one place, CONV-006), then fill it exactly as the plain heap
/// `ArrayRepeat` would. `strategy` is the sema-stamped libc-heap tier
/// (`decide_array_repeat` forces `LibcMalloc` for a headered buffer, so
/// the paired `FreeArray` / `DropArray` releases it via `libc::free`).
fn array_repeat_headered<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    count: &HirExpr,
    uninit_ok: bool,
    strategy: HirAllocStrategy,
    fill_byte: Option<u8>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let zero_fill = fill_byte == Some(0);
    // `malloc_array` guards a negative count itself; the guard goes when sema
    // proved the count non-negative. Read off the recorded interval, not off the
    // count's shape: a literal is the narrowest way to be non-negative, and asking
    // the expression re-derives a fact sema already holds (CONV-001). A count of
    // `0` is a valid header-only allocation, so the floor is `>= 0`.
    let runtime_check = if read::program::count_is_nonneg(cg, count.id) {
        MallocRuntimeCheck::None
    } else {
        MallocRuntimeCheck::RequireNonNegative
    };
    // Zero the payload only when a zero fill is actually wanted: an
    // `uninit_ok` buffer is fully overwritten by a following loop, so
    // zeroing would be dead work.
    let zero_data = zero_fill && !uninit_ok;
    let buffer = crate::hir_codegen::mem::malloc_array(
        cg,
        &value.ty,
        count,
        strategy,
        runtime_check,
        zero_data,
        None,
    )?;
    // `uninit_ok` skips the fill (loop initialises it); a zero fill was
    // already handled by `zero_data`. Only a non-zero fill remains.
    if uninit_ok || zero_fill {
        return Ok(buffer);
    }
    let buffer_ptr = buffer.expect_pointer("array_repeat_headered")?;
    // Fill exactly the slots `malloc_array` allocated by reading the count
    // back from the buffer's `[capacity|length]` header — never by lowering
    // `count` a second time. `count` may carry a side effect (`[v; getN()]`):
    // a second evaluation could observe a larger value than the allocation
    // sized the buffer for and overrun it. The header length is the i64
    // element count `malloc_array_core` stored at `ARRAY_LEN_OFFSET`.
    let len_slot = crate::hir_codegen::mem::header_slot(
        cg,
        buffer_ptr,
        axle_common::limits::ARRAY_HEADER_SIZE,
        axle_common::limits::ARRAY_LEN_OFFSET,
        crate::labels::LL_ARR_HDR_LEN_GEP,
    )?;
    let count_v = axle_codegen_kernel::expect_int(
        cg.ir()
            .load_at(len_slot, crate::labels::LL_ARR_HDR_LEN_LOAD)?,
        "dynamic-array length header is i64",
    )?;
    let v_raw = cg.lower_expr(value)?;
    let v = crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;
    let fill_byte_v = fill_byte
        .map(|b| cg.ir().const_exact(cg.context.i8_type(), i128::from(b)))
        .transpose()?;
    fill_heap_buffer_with(cg, buffer_ptr, &value.ty, count_v, v, fill_byte_v)?;
    Ok(buffer)
}

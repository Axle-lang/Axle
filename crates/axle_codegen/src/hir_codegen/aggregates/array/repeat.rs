//! `T[count]` / `T[count](value)` orchestrator — dispatches between
//! the stack-alloc, calloc, malloc, and huge-alloc fast paths and
//! drives the fill phase.

use axle_hir::HirExpr;
use inkwell::values::BasicValueEnum;

use super::alloc::{malloc_array_buffer, try_calloc_buffer, try_stack_alloc_buffer};
use super::fill::{byte_replicable_fill_byte, fill_heap_buffer_with};
use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

/// `T[count]` / `T[count](value)` lowering. The parser normalised the
/// surface form so we always have a concrete `value` expression
/// alongside the count. The result is `HeapOwned<T>` so large arrays
/// (`boolean[2_000_000]`) live on the heap rather than burning the
/// caller's stack frame; sema already enforced the count is a
/// non-negative integer literal, so the runtime just has to malloc,
/// fill, and hand back the heap pointer.
///
/// `uninit_ok = true` is set by the sema `uninit_alloc` transform
/// when the array is provably overwritten in full immediately after
/// creation (the canonical `let arr = T[N]; for (i of 0..N) arr[i] = …;`
/// shape). In that case we drop the zero-fill entirely and emit
/// `malloc` — the user's loop is the real initialiser, the calloc
/// `memset(0)` would be wasted bandwidth (40 Mo per `i32[10_000_000]`).
pub(in crate::hir_codegen) fn array_repeat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    count: &HirExpr,
    uninit_ok: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&value.ty)?;
    let count_v = cg.lower_expr(count)?.into_int_value();
    // Lower the fill value once and decide between three emission
    // paths depending on its bit pattern:
    //
    //   - all-zero bytes  → `calloc(count, sizeof(elem))` when
    //     `count` and `sizeof(elem)` are statically known. One
    //     libc call replaces malloc + memset and skips zero-fill
    //     entirely on calloc-from-mmap pages.
    //   - byte-replicable → `malloc(N) + memset(buf, byte, N)`,
    //     same as the previous fast path.
    //   - non-replicable  → `malloc(N) + open-coded loop store`.
    //
    // The `uninit_ok` short-circuit kicks in before any of those:
    // sema certified that no read of the buffer can observe the
    // initial bit pattern, so we skip both the zero-fill and the
    // open-coded loop and return the raw malloc'd pointer.
    let v_raw = cg.lower_expr(value)?;
    let v = crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;
    if uninit_ok {
        let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v)?;
        return Ok(buffer.into());
    }
    let fill_byte = byte_replicable_fill_byte(cg, v);
    let is_zero_fill = fill_byte
        .and_then(|b| b.get_zero_extended_constant())
        .map(|b| b == 0)
        .unwrap_or(false);
    // Stack-allocation fast path: byte-replicable fills under
    // `STACK_ALLOC_BYTES_THRESHOLD` skip the heap entirely. An entry-
    // block alloca + `@llvm.memset` is faster than `@calloc` /
    // `@malloc` + `@llvm.memset` because:
    //   - no syscall (mmap / sbrk in libc),
    //   - no page fault on first touch (stack pages are pre-faulted
    //     by the program loader / earlier frames),
    //   - the alloca lives in the entry block so LLVM's `mem2reg` /
    //     `sroa` can promote individual slots to registers when the
    //     access pattern is small and predictable.
    // Skipped on non-zero replicable fills + small enough sizes —
    // the codegen for those was already going through libc calloc/
    // malloc anyway, and the threshold keeps the stack frame growth
    // bounded so this never starves a recursive caller.
    if let Some(byte) = fill_byte {
        if let Some(buffer) =
            try_stack_alloc_buffer(cg, elem_storage_ty, count_v, byte, is_zero_fill)?
        {
            return Ok(buffer.into());
        }
    }
    if is_zero_fill {
        if let Some(buffer) = try_calloc_buffer(cg, elem_storage_ty, count_v)? {
            return Ok(buffer.into());
        }
    }
    let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v)?;
    fill_heap_buffer_with(cg, buffer, elem_storage_ty, count_v, v, fill_byte)?;
    Ok(buffer.into())
}

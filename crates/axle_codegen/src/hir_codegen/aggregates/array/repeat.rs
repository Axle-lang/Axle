//! `T[count]` / `T[count](value)` orchestrator — dispatches on the
//! sema-stamped [`HirAllocStrategy`] to the matching emission path.
//!
//! The decision (stack / calloc / malloc / huge-alloc tier) was
//! lifted out of codegen by
//! `axle_sema::hir_builder::analysis::alloc_routing`. Codegen is now
//! a transcripteur: it matches on the variant and emits the
//! corresponding LLVM IR sequence.

use axle_hir::{HirAllocStrategy, HirExpr};
use inkwell::values::BasicValueEnum;

use super::alloc::{malloc_array_buffer, try_calloc_buffer, try_stack_alloc_buffer};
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
    let v_raw = cg.lower_expr(value)?;
    let v = crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;

    // `uninit_ok` always short-circuits to a raw malloc/huge_alloc:
    // the user's loop is the real initialiser, no fill needed.
    if uninit_ok {
        let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v)?;
        return Ok(buffer.into());
    }

    match strategy {
        HirAllocStrategy::StackAlloca => {
            let byte = byte_replicable_fill_byte(cg, v).ok_or_else(|| {
                internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL)
            })?;
            let is_zero_fill = byte
                .get_zero_extended_constant()
                .map(|b| b == 0)
                .unwrap_or(false);
            let buffer =
                try_stack_alloc_buffer(cg, elem_storage_ty, count_v, byte, is_zero_fill)?
                    .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_STACK_ALLOCA_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcCalloc | HirAllocStrategy::HugeCalloc => {
            // try_calloc_buffer internally routes between libc calloc
            // and huge_calloc on the same threshold sema used, so it
            // produces the matching call.
            let buffer = try_calloc_buffer(cg, elem_storage_ty, count_v)?
                .ok_or_else(|| internal_err(msg::ARRAY_REPEAT_CALLOC_FAILED))?;
            Ok(buffer.into())
        }
        HirAllocStrategy::LibcMalloc | HirAllocStrategy::HugeAlloc => {
            // malloc_array_buffer internally routes between
            // malloc and huge_alloc on the same threshold sema used.
            let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v)?;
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

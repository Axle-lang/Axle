//! `[a, b, c]` literals + `T[count]` / `T[count](value)` constructors.
//!
//! Two emission shapes:
//!
//! * `[a, b, c]` (HIR `ArrayInit`) — alloca on the stack, populate
//!   slot by slot, load as a basic value.
//! * `T[count](value)` (HIR `ArrayRepeat`) — heap-allocate via
//!   `build_array_malloc` and keep the buffer pointer as the SSA
//!   result. The fill phase then dispatches between a single
//!   `llvm.memset` intrinsic (when `value` is a byte-replicable
//!   constant) and an open-coded element loop (everything else).

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;
use inkwell::IntPredicate;

pub(in crate::hir_codegen) fn array_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(array_ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, labels::LL_ARRAY_ALLOCA)?;

    let arr_ty = llvm_ty.into_array_type();
    let elem_hir = array_element_hir(array_ty);
    let i32_ty = cg.context.i32_type();
    for (i, e) in elements.iter().enumerate() {
        let v_raw = cg.lower_expr(e)?;
        let v = match elem_hir {
            Some(et) => super::super::array_storage::widen_to_storage(cg, v_raw, et)?,
            None => v_raw,
        };
        let idx0 = i32_ty.const_int(0, false);
        let idx_i = i32_ty.const_int(i as u64, false);
        let gep = unsafe {
            cg.mcg.builder.build_in_bounds_gep(
                arr_ty.as_basic_type_enum(),
                alloca,
                &[idx0, idx_i],
                &labels::ll_array_elem(i),
            )?
        };
        cg.mcg.builder.build_store(gep, v)?;
    }
    cg.mcg
        .builder
        .build_load(llvm_ty, alloca, labels::LL_ARR_LOAD)
        .map_err(Into::into)
}

/// Pull the HIR element type out of an `Array` so callers can ask
/// the storage helpers whether it needs widening. Non-array types
/// (the caller hit `array_init` through an unusual path) return
/// `None` and the caller stores the value as-is.
fn array_element_hir(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array { elem, .. } => Some(elem),
        _ => None,
    }
}

/// `T[count]` / `T[count](value)` lowering. The parser normalised the
/// surface form so we always have a concrete `value` expression
/// alongside the count. The result is `HeapOwned<T>` so large arrays
/// (`boolean[2_000_000]`) live on the heap rather than burning the
/// caller's stack frame; sema already enforced the count is a
/// non-negative integer literal, so the runtime just has to malloc,
/// fill, and hand back the heap pointer.
pub(in crate::hir_codegen) fn array_repeat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    count: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&value.ty)?;
    let count_v = cg.lower_expr(count)?.into_int_value();
    let buffer =
        cg.mcg
            .builder
            .build_array_malloc(elem_storage_ty, count_v, labels::LL_MALLOC_ARR)?;
    fill_heap_buffer(cg, buffer, elem_storage_ty, count_v, value)?;
    Ok(buffer.into())
}

/// Walk a freshly-malloc'd `count`-element heap buffer and store
/// `value` into every slot. The fast path emits a single
/// `llvm.memset.p0.i*` intrinsic when `value` is a byte-replicable
/// constant — covers `i32[N] = i32[N]` (zeros), `boolean[N] = boolean[N]`
/// (false bytes), `boolean[N](true)` (0x01 bytes), pointer arrays
/// initialised to `null`, etc. LLVM's backend lowers `memset` to
/// `rep stosb` / SIMD stores, which is orders of magnitude faster
/// than an open-coded element loop at -O0 and what the
/// `loop-idiom-recognize` pass would do at -O3 anyway.
///
/// The fallback path (non-replicable fill values, e.g.
/// `i32[N](read_random())`) keeps the original loop emission. The
/// loop counter takes its width from `count` so a 64-bit count
/// drives a 64-bit induction variable.
fn fill_heap_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: inkwell::values::PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
    value: &HirExpr,
) -> Result<(), CodegenError> {
    let v_raw = cg.lower_expr(value)?;
    let v = super::super::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;

    if let Some(byte) = byte_replicable_fill_byte(cg, v) {
        return emit_memset_fill(cg, buffer, elem_ty, count, byte);
    }
    emit_loop_fill(cg, buffer, elem_ty, count, v)
}

/// Lower the fast path — a single `llvm.memset` intrinsic call that
/// stamps `byte` across `count * sizeof(elem_ty)` bytes starting at
/// `buffer`. Returns the same shape as the loop fallback: the
/// builder is positioned at a fresh continuation block once the
/// fill is done, so the caller can keep emitting downstream IR
/// against `buffer`.
fn emit_memset_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: inkwell::values::PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
    byte: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let elem_size = elem_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_UNSIZED_ELEMENT))?;
    // `elem_ty.size_of()` returns an `i64` constant. Bring `count`
    // up to that width so `build_int_mul` doesn't trip on
    // mismatched widths. `build_int_z_extend_or_bit_cast` is the
    // no-op when the widths already match.
    let count_i64 = cg.mcg.builder.build_int_z_extend_or_bit_cast(
        count,
        elem_size.get_type(),
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let total_bytes =
        cg.mcg
            .builder
            .build_int_mul(count_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    // `build_memset(dest, align, val, size)` lowers to
    // `@llvm.memset.p0.iN(ptr, i8 val, iN size, i1 isvolatile)`.
    // Alignment 1 is conservative; LLVM widens the access to the
    // natural alignment when it can prove `buffer` was malloc'd.
    cg.mcg.builder.build_memset(buffer, 1, byte, total_bytes)?;
    Ok(())
}

/// Fallback: open-coded fill loop for values that aren't a single
/// byte pattern (e.g. an `i32` literal whose top bytes differ from
/// its low byte). Same shape as the original implementation.
fn emit_loop_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: inkwell::values::PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    let counter_ty = count.get_type();
    let zero = counter_ty.const_int(0, false);
    let one = counter_ty.const_int(1, false);

    let function = cg
        .mcg
        .builder
        .get_insert_block()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_NO_INSERT_BLOCK))?
        .get_parent()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_DETACHED_BLOCK))?;
    let cond_bb = cg
        .context
        .append_basic_block(function, labels::LL_ARR_FILL_COND);
    let body_bb = cg
        .context
        .append_basic_block(function, labels::LL_ARR_FILL_BODY);
    let exit_bb = cg
        .context
        .append_basic_block(function, labels::LL_ARR_FILL_EXIT);

    let counter = cg.build_entry_alloca(counter_ty.into(), labels::LL_ARR_FILL_I)?;
    cg.mcg.builder.build_store(counter, zero)?;
    cg.mcg.builder.build_unconditional_branch(cond_bb)?;

    cg.mcg.builder.position_at_end(cond_bb);
    let cur = cg
        .mcg
        .builder
        .build_load(counter_ty, counter, labels::LL_ARR_FILL_CUR)?
        .into_int_value();
    let cmp =
        cg.mcg
            .builder
            .build_int_compare(IntPredicate::ULT, cur, count, labels::LL_ARR_FILL_CMP)?;
    cg.mcg
        .builder
        .build_conditional_branch(cmp, body_bb, exit_bb)?;

    cg.mcg.builder.position_at_end(body_bb);
    let gep = unsafe {
        cg.mcg
            .builder
            .build_in_bounds_gep(elem_ty, buffer, &[cur], labels::LL_ARR_FILL_GEP)?
    };
    cg.mcg.builder.build_store(gep, v)?;
    let next = cg
        .mcg
        .builder
        .build_int_add(cur, one, labels::LL_ARR_FILL_NEXT)?;
    cg.mcg.builder.build_store(counter, next)?;
    cg.mcg.builder.build_unconditional_branch(cond_bb)?;

    cg.mcg.builder.position_at_end(exit_bb);
    Ok(())
}

/// If `value` is a constant integer / pointer whose bit pattern is
/// the same byte repeated across its full width, return that byte
/// as an `i8` constant ready for `build_memset`. Returns `None` for
/// non-constants, floats, or constants whose bytes differ.
///
/// Exhaustive test cases: all-zeros (any width), all-ones (i8 0xFF,
/// i32 0xFFFFFFFF, …), `i8 0x42`. Excluded: `i32 0x12345678`
/// (bytes differ), float zero (we don't bit-cast through float
/// representation here — `build_memset` requires an i8 argument
/// and the fast path falls back to the loop, which is harmless).
fn byte_replicable_fill_byte<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
) -> Option<inkwell::values::IntValue<'ctx>> {
    let int_val = match value {
        BasicValueEnum::IntValue(iv) => iv,
        BasicValueEnum::PointerValue(pv) if pv.is_null() => {
            return Some(cg.context.i8_type().const_zero());
        }
        _ => return None,
    };
    if !int_val.is_const() {
        return None;
    }
    let raw = int_val.get_zero_extended_constant()?;
    let width = int_val.get_type().get_bit_width();
    if width == 0 || width > 64 {
        return None;
    }
    let lowest_byte = raw & 0xFF;
    let bytes = (width / 8).max(1);
    // Reconstruct the value from the lowest byte tiled `bytes`
    // times — if that matches `raw` (masked to `width` bits), the
    // bit pattern is byte-replicable.
    let mut tiled: u64 = 0;
    for i in 0..bytes {
        tiled |= lowest_byte << (i * 8);
    }
    let mask: u64 = if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    };
    if (raw & mask) == (tiled & mask) {
        Some(cg.context.i8_type().const_int(lowest_byte, false))
    } else {
        None
    }
}

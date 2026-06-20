//! Heap-buffer fill paths.
//!
//! Two paths share the same caller surface:
//!
//! * `emit_memset_fill` — single `llvm.memset.p0.i*` intrinsic call
//!   when `value` is a byte-replicable constant (zeros, all-ones,
//!   byte-repeated patterns).
//! * `emit_loop_fill` — open-coded element loop fallback when the
//!   fill value's bytes differ.
//!
//! `byte_replicable_fill_byte` classifies the value once for the
//! caller so the orchestrator can pick the path without re-walking
//! the SSA pattern.

use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::IntPredicate;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Walk a freshly-malloc'd `count`-element heap buffer and store
/// `value` into every slot. The fast path emits a single
/// `llvm.memset.p0.i*` intrinsic when `value` is a byte-replicable
/// constant — covers `i32[N] = i32[N]` (zeros), `bool[N] = bool[N]`
/// (false bytes), `bool[N](true)` (0x01 bytes), pointer arrays
/// initialised to `null`, etc. LLVM's backend lowers `memset` to
/// `rep stosb` / SIMD stores, which is orders of magnitude faster
/// than an open-coded element loop at -O0 and what the
/// `loop-idiom-recognize` pass would do at -O3 anyway.
///
/// The fallback path (non-replicable fill values, e.g.
/// `i32[N](read_random())`) keeps the original loop emission. The
/// loop counter takes its width from `count` so a 64-bit count
/// drives a 64-bit induction variable.
/// Fill `buffer` with the already-lowered (and storage-widened)
/// `value`. The caller has computed the byte-replicable byte (if
/// any) so we don't classify twice.
pub(super) fn fill_heap_buffer_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
    fill_byte: Option<IntValue<'ctx>>,
) -> Result<(), CodegenError> {
    if let Some(byte) = fill_byte {
        return emit_memset_fill(cg, buffer, elem_ty, count, byte);
    }
    emit_loop_fill(cg, buffer, elem_ty, count, v)
}

/// Lower the fast path — a single `llvm.memset` intrinsic call that
/// stamps `byte` across `count * sizeof(elem_ty)` bytes starting at
/// `buffer`.
fn emit_memset_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: IntValue<'ctx>,
    byte: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let elem_size = elem_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_UNSIZED_ELEMENT))?;
    let i64_ty = elem_size.get_type();

    // Constant-fold `count * sizeof(elem)` at emission time when
    // both operands are compile-time constants. inkwell's
    // `size_of()` returns a `ptrtoint sizeof` constexpr, so naive
    // emission produces
    //   `mul (i64 ptrtoint (ptr getelementptr (i8, null, i32 1) to i64),
    //        i64 N)`
    // which LLVM eventually folds — but pollutes the IR at every
    // opt level below -O1 and bloats compile time. Emit `i64 N`
    // directly when count is a literal and the elem is a known-
    // scalar type whose byte width we can resolve at codegen time.
    // Buffer is a typed array `[N x elem_ty]` (heap from
    // `build_array_malloc` or stack alloca). Its alignment is at
    // least the element's natural alignment, which for primitive
    // scalars equals their byte size (i32 → 4, i64 → 8, f32 → 4,
    // f64 → 8, bool/char/i8 → 1). Pass that through to LLVM so the
    // memset lowering can widen to vector stores ; aggregates fall
    // back to align 1 — LLVM can still widen when it proves the
    // buffer's provenance, but it has nothing to start from.
    let align = scalar_byte_size(elem_ty).unwrap_or(1) as u32;

    if let (Some(c), Some(s)) = (
        count.get_zero_extended_constant(),
        scalar_byte_size(elem_ty),
    ) {
        let total = i64_ty.const_int(c.saturating_mul(s), false);
        cg.mcg.builder.build_memset(buffer, align, byte, total)?;
        return Ok(());
    }

    // `elem_ty.size_of()` returns an `i64` constant. Bring `count`
    // up to that width so `build_int_mul` doesn't trip on
    // mismatched widths. `build_int_z_extend_or_bit_cast` is the
    // no-op when the widths already match.
    let count_i64 = cg.mcg.builder.build_int_z_extend_or_bit_cast(
        count,
        i64_ty,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let total_bytes =
        cg.mcg
            .builder
            .build_int_mul(count_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    // `build_memset(dest, align, val, size)` lowers to
    // `@llvm.memset.p0.iN(ptr, i8 val, iN size, i1 isvolatile)`.
    cg.mcg
        .builder
        .build_memset(buffer, align, byte, total_bytes)?;
    Ok(())
}

/// Concrete byte size of a primitive LLVM type, when known at codegen
/// time without going through the `ptrtoint sizeof` constexpr.
/// Returns `None` for aggregates / pointers / vector types whose
/// layout is data-layout dependent and best left to the LLVM optimiser.
///
/// Shared with `loops::idiom::compute_byte_extent` so the for-of-range
/// memset path also folds `count * sizeof(elem)` to a literal when both
/// are statically known. Without this, every memset emits the
/// `mul (i64 ptrtoint (...))` constexpr that LLVM only fully resolves
/// past the early simplification passes.
pub(in crate::hir_codegen) fn scalar_byte_size(
    ty: inkwell::types::BasicTypeEnum<'_>,
) -> Option<u64> {
    use inkwell::types::BasicTypeEnum;
    match ty {
        BasicTypeEnum::IntType(it) => {
            // LLVM stores `iN` in `(N + 7) / 8` bytes, padded up to
            // the next power of two for store width. Match LLVM's
            // standard alloc-size rounding.
            let bits = it.get_bit_width();
            Some(match bits {
                1 | 8 => 1,
                16 => 2,
                32 => 4,
                64 => 8,
                _ => return None,
            })
        }
        BasicTypeEnum::FloatType(ft) => {
            // inkwell 0.9 doesn't expose `get_bit_width` on FloatType;
            // identify via context-equality with the canonical f32/f64.
            let ctx_ref = ft.get_context();
            if ft == ctx_ref.f32_type() {
                Some(4)
            } else if ft == ctx_ref.f64_type() {
                Some(8)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Fallback: open-coded fill loop for values that aren't a single
/// byte pattern (e.g. an `i32` literal whose top bytes differ from
/// its low byte).
fn emit_loop_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: IntValue<'ctx>,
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
    // SAFETY: `cur` is the loop counter, kept in `0..count` by the
    // `ULT cur, count` guard above, and `buffer` is the `count`-element
    // allocation being filled — so the in-bounds GEP never steps past
    // the backing storage.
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

/// If `value` is a constant whose bit pattern is the same byte
/// repeated across its full width, return that byte as an `i8`
/// constant ready for `build_memset`. Returns `None` for
/// non-constants or constants whose bytes differ.
///
/// Exhaustive test cases: all-zeros (any width, integer or float),
/// all-ones (i8 0xFF, i32 0xFFFFFFFF, …), `i8 0x42`. Excluded:
/// `i32 0x12345678` (bytes differ), `-0.0` (sign bit set in the top
/// byte — not byte-replicable). Float-zero acceptance must stay in
/// lockstep with `axle_sema::hir_analyses::alloc_routing::strategy::
/// byte_replicable_fill_byte`, otherwise sema picks `StackAlloca`
/// for a `f64[N] = f64[N]` site that codegen can't honour.
pub(super) fn byte_replicable_fill_byte<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
) -> Option<IntValue<'ctx>> {
    let int_val = match value {
        BasicValueEnum::IntValue(iv) => iv,
        BasicValueEnum::PointerValue(pv) if pv.is_null() => {
            return Some(cg.context.i8_type().const_zero());
        }
        BasicValueEnum::FloatValue(fv) => {
            // Only `+0.0` is byte-replicable (all bits zero). `-0.0`
            // carries the sign bit in its top byte; NaN / Inf / any
            // non-zero literal differ across bytes too. inkwell
            // exposes the constant value via `get_constant()`; the
            // bool it returns is the "loses information" flag from
            // `LLVMConstRealGetDouble`, which we don't care about.
            let (val, _lossy) = fv.get_constant()?;
            if val == 0.0 && !val.is_sign_negative() {
                return Some(cg.context.i8_type().const_zero());
            }
            return None;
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

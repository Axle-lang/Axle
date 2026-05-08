//! `for (i of lo..hi)` body-shape recognition that collapses to a
//! single `llvm.memset` / `llvm.memcpy` intrinsic call.
//!
//! Two patterns are recognised today:
//!
//! 1. **Constant fill** — `for (i of lo..hi) { arr[i] = byte_const; }`
//!    where `byte_const` is byte-replicable (`false`, `true`, `0`,
//!    `0xFF`, `null`, …). Lowered to
//!    `@llvm.memset(arr + lo, byte, (hi - lo) * sizeof(elem))`.
//!
//! 2. **Element copy** — `for (i of lo..hi) { dst[i] = src[i]; }`
//!    where `src` and `dst` are distinct heap-pointer locals of the
//!    same element type. Lowered to
//!    `@llvm.memcpy(dst + lo, src + lo, (hi - lo) * sizeof(elem))`.
//!
//! Both shapes require:
//!   * The body is exactly one `Expression(Assign(...))` statement.
//!   * The lvalue is `arr[i]` where `i` is the induction local.
//!   * The range is half-open `lo..hi` (inclusive `lo..=hi` is also
//!     accepted — the byte count is recomputed `(hi - lo + 1)`).
//!
//! The matcher returns `Ok(true)` when the loop has been emitted as
//! an intrinsic; the caller then skips its own loop emission. On a
//! shape miss it returns `Ok(false)` and emits nothing, so the
//! caller falls back to the canonical scalar loop.
//!
//! Safety: `memset` is always safe (it doesn't observe the source);
//! `memcpy` requires `src` and `dst` to be **different SSA buffer
//! pointers** — same-buffer copies (`arr[i] = arr[i]`) are skipped
//! via [`is_same_buffer`] so we never feed an aliasing pair to
//! `llvm.memcpy` (which is documented as undefined under overlap).

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirIndexExpr, HirLValue, HirRangeBinary,
    HirStmtKind, HirType, LocalId,
};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

/// Try to lower `body` as a memset/memcpy idiom. Returns `Ok(true)`
/// if an intrinsic was emitted (caller skips its own loop), `Ok(false)`
/// if the body shape doesn't match (caller falls back).
///
/// `range` is the loop's `lo..hi` (or `lo..=hi`) bounds; `induction`
/// is the loop variable's `LocalId`.
pub(super) fn try_lower_array_fill_or_copy<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    induction: LocalId,
    range: &HirRangeBinary,
    body: &HirBlock,
) -> Result<bool, CodegenError> {
    let assign = match single_index_assign(body) {
        Some(a) => a,
        None => return Ok(false),
    };
    let (receiver, idx) = match &assign.target {
        HirLValue::Index { receiver, idx } => (receiver.as_ref(), idx.as_ref()),
        _ => return Ok(false),
    };
    if !is_local_with_id(idx, induction) {
        return Ok(false);
    }

    // Only fire for receivers we can resolve to a single SSA buffer
    // pointer with `lower_expr`. That's the heap-pointer wrapper
    // family (`HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`,
    // `ArenaRef<T>`) — `lower_expr` of those Locals yields the
    // payload pointer through the per-block heap-pointer cache.
    // Inline `Array<T, N>` Locals would lower to an aggregate
    // ArrayValue (not a pointer), so we'd need to mirror
    // `mem::index::receiver_base_ptr` to grab the alloca pointer
    // instead — out of scope for this peephole. Inline arrays fall
    // back to the scalar loop, which is fine: they're typically
    // small enough that the loop is no slower than the call setup.
    if !receiver.ty.is_pointer_like() {
        return Ok(false);
    }

    let elem_hir = match receiver.ty.peel_indexable() {
        Some(t) => t,
        None => return Ok(false),
    };

    // Try memset first — `arr[i] = byte_const` is the simpler shape.
    if let Some(byte) = byte_replicable_value(cg, &assign.value, elem_hir) {
        return emit_memset_for_range(cg, receiver, range, elem_hir, byte).map(|_| true);
    }

    // Then memcpy — `dst[i] = src[i]` over distinct buffers. The
    // source buffer must also be pointer-like for the same reason.
    if let Some(src_recv) = matching_index_load(&assign.value, induction) {
        if !src_recv.ty.is_pointer_like() {
            return Ok(false);
        }
        // Element types must match so the byte count is well-defined.
        if !same_element_type(&receiver.ty, &src_recv.ty) {
            return Ok(false);
        }
        return emit_memcpy_for_range(cg, receiver, src_recv, range, elem_hir).map(|_| true);
    }

    Ok(false)
}

/// Match `body` against the canonical
/// `Expression(Assign(Index(...), value))` single-statement shape.
/// Returns `None` for any other shape — multi-stmt body, tail
/// expression, non-assign, non-index target, …
fn single_index_assign(body: &HirBlock) -> Option<&HirAssignExpr> {
    if body.stmts.len() != 1 || body.result.is_some() {
        return None;
    }
    let stmt = &body.stmts[0];
    let expr = match &stmt.kind {
        HirStmtKind::Expression(e) => e,
        _ => return None,
    };
    match &expr.kind {
        HirExprKind::Assign(a) => Some(a),
        _ => None,
    }
}

/// `true` iff `expr` is a bare `Local(target)` reference.
fn is_local_with_id(expr: &HirExpr, target: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(id) if *id == target)
}

/// `true` iff two HIR types share the same array element shape —
/// peeled to the indexable element on both sides and structurally
/// equal. Used to gate memcpy: copying between buffers of different
/// element widths can't be a single `llvm.memcpy` call.
fn same_element_type(a: &HirType, b: &HirType) -> bool {
    let Some(ea) = a.peel_indexable() else {
        return false;
    };
    let Some(eb) = b.peel_indexable() else {
        return false;
    };
    ea == eb
}

/// If `value` is a `Index(other_recv, induction)` — i.e. a load of
/// `other_recv[i]` where `i` is the loop variable — return the
/// receiver expression. Used to spot the memcpy pattern
/// `dst[i] = src[i]`.
fn matching_index_load(value: &HirExpr, induction: LocalId) -> Option<&HirExpr> {
    match &value.kind {
        HirExprKind::Index(HirIndexExpr { receiver, idx }) => {
            if is_local_with_id(idx, induction) {
                Some(receiver.as_ref())
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Returns `Some(byte)` if `value` is a constant literal whose
/// storage bytes are all the same — that's the only shape
/// `llvm.memset` can fill in one call.
///
/// All analysis happens at the HIR level: we never call `lower_expr`
/// here. Earlier versions lowered first and inspected the LLVM
/// `IntValue`, leaving orphan IR in the current basic block whenever
/// the byte check then failed. The HIR-only path keeps the BB clean
/// when the memset idiom doesn't apply.
///
/// `elem_hir` is the array's element HIR type — `Bool` storage is
/// `i8`, so `false`/`true` always produce 1 replicable byte.
fn byte_replicable_value<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    elem_hir: &HirType,
) -> Option<IntValue<'ctx>> {
    let byte = try_extract_byte_from_hir(value, elem_hir)?;
    Some(cg.context.i8_type().const_int(byte as u64, false))
}

/// Storage byte size of an array element type. Only the primitives
/// the array-init lowerer actually accepts — composites (`User`,
/// `Tuple`, …) and pointer-like types are too varied to byte-replicate
/// reliably here.
fn storage_byte_size(elem: &HirType) -> Option<u32> {
    Some(match elem {
        HirType::Bool | HirType::I8 => 1,
        HirType::I16 => 2,
        HirType::I32 | HirType::F32 | HirType::Char => 4,
        HirType::I64 | HirType::F64 => 8,
        _ => return None,
    })
}

/// HIR-only mirror of the previous `extract_replicable_byte`. Computes
/// the lowest byte then verifies that the value's `bytes`-byte storage
/// is filled with the same byte. No IR is emitted in the process.
fn try_extract_byte_from_hir(value: &HirExpr, elem_hir: &HirType) -> Option<u8> {
    let bytes = storage_byte_size(elem_hir)?;
    // `Char` literals are emitted as `IntLiteral(c as i64)` in HIR;
    // boolean literals are 0/1, null is 0.
    let raw: u64 = match &value.kind {
        HirExprKind::IntLiteral(v) => *v as u64,
        HirExprKind::BoolLiteral(b) => {
            if *b {
                1
            } else {
                0
            }
        }
        HirExprKind::CharLiteral(c) => *c as u32 as u64,
        HirExprKind::NullLiteral => 0,
        HirExprKind::FloatLiteral(f) => match elem_hir {
            HirType::F32 => (*f as f32).to_bits() as u64,
            HirType::F64 => f.to_bits(),
            _ => return None,
        },
        _ => return None,
    };
    let lowest = (raw & 0xFF) as u8;
    let mut tiled: u64 = 0;
    for i in 0..bytes {
        tiled |= (lowest as u64) << (i * 8);
    }
    let mask: u64 = if bytes >= 8 {
        u64::MAX
    } else {
        (1u64 << (bytes * 8)) - 1
    };
    if (raw & mask) == (tiled & mask) {
        Some(lowest)
    } else {
        None
    }
}

/// Emit `@llvm.memset(arr + lo*size, byte, (hi - lo)*size)` and
/// position the builder right after it. The buffer pointer is
/// resolved through the same path as `mem::index` so heap-pointer
/// locals get their cached payload pointer.
fn emit_memset_for_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    range: &HirRangeBinary,
    elem_hir: &HirType,
    byte: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?;
    let elem_size = storage_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::MEMSET_IDIOM_UNSIZED))?;
    let buffer = resolve_array_buffer_ptr(cg, receiver)?;

    let (start_offset_bytes, total_bytes) = compute_byte_extent(cg, range, elem_size, storage_ty)?;
    let dst = if is_zero_constant(start_offset_bytes) {
        buffer
    } else {
        let i8_ty = cg.context.i8_type();
        unsafe {
            cg.mcg.builder.build_in_bounds_gep(
                i8_ty,
                buffer,
                &[start_offset_bytes],
                labels::LL_INDEX_GEP,
            )?
        }
    };
    cg.mcg.builder.build_memset(dst, 1, byte, total_bytes)?;
    // Memset writes through `buffer` — the value caches no longer
    // reflect memory. The buffer-pointer SSA identity is unchanged
    // though, so keep the heap_ptr_cache_fn primed by var_decl alive
    // (avoids re-loading `ptr, ptr %arr` at every later index site).
    cg.invalidate_loads_through_buffer();
    Ok(())
}

/// Emit `@llvm.memcpy(dst + lo*size, src + lo*size, (hi - lo)*size)`
/// after rejecting the same-buffer case (which would alias and is
/// undefined for `memcpy`).
fn emit_memcpy_for_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dst_recv: &HirExpr,
    src_recv: &HirExpr,
    range: &HirRangeBinary,
    elem_hir: &HirType,
) -> Result<(), CodegenError> {
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?;
    let elem_size = storage_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::MEMCPY_IDIOM_UNSIZED))?;
    let dst_buffer = resolve_array_buffer_ptr(cg, dst_recv)?;
    let src_buffer = resolve_array_buffer_ptr(cg, src_recv)?;
    if is_same_buffer(dst_buffer, src_buffer) {
        // Source and destination are the same SSA buffer — `arr[i] = arr[i]`
        // is a no-op, but `llvm.memcpy` with overlapping ranges is UB.
        // Emit nothing and let the (no-op) scalar loop be skipped by the
        // caller; the loop body has no other side effects.
        return Ok(());
    }

    let (start_offset_bytes, total_bytes) = compute_byte_extent(cg, range, elem_size, storage_ty)?;
    let i8_ty = cg.context.i8_type();
    let dst_ptr = if is_zero_constant(start_offset_bytes) {
        dst_buffer
    } else {
        unsafe {
            cg.mcg.builder.build_in_bounds_gep(
                i8_ty,
                dst_buffer,
                &[start_offset_bytes],
                labels::LL_INDEX_GEP,
            )?
        }
    };
    let src_ptr = if is_zero_constant(start_offset_bytes) {
        src_buffer
    } else {
        unsafe {
            cg.mcg.builder.build_in_bounds_gep(
                i8_ty,
                src_buffer,
                &[start_offset_bytes],
                labels::LL_INDEX_GEP,
            )?
        }
    };
    cg.mcg
        .builder
        .build_memcpy(dst_ptr, 1, src_ptr, 1, total_bytes)?;
    // Same rationale as `emit_memset_for_range`: the buffer pointer
    // SSA identity stays constant; only memory contents change.
    cg.invalidate_loads_through_buffer();
    Ok(())
}

/// `true` when both pointers refer to the exact same SSA value —
/// the only case where memcpy would alias unconditionally. Distinct
/// SSA pointers might still alias at runtime (heap re-aliasing,
/// field-shared receivers); the trivial textual check is sound
/// for the common case of two distinct local arrays. Real alias
/// analysis is out of scope for the current ownership pass.
fn is_same_buffer<'ctx>(a: PointerValue<'ctx>, b: PointerValue<'ctx>) -> bool {
    use inkwell::values::AsValueRef;
    a.as_value_ref() == b.as_value_ref()
}

/// Resolve `receiver` to its underlying heap-buffer pointer.
///
/// Audit Phase F3 collapsed the previous thin `lower_expr` +
/// pointer-or-spill wrapper into a delegation through
/// [`super::super::mem::receiver_base_ptr`] so the idiom recognizer
/// shares the per-block `heap_ptr_cache` plumbing used by the scalar
/// read/write paths emitted via [`super::super::mem::compute_index_gep`].
/// Without that delegation, an `arr[i] = arr[j]` memcpy peephole
/// would re-emit `load ptr, ptr %arr` against the alloca, producing
/// a distinct SSA pointer from the one the GEP cache keys against
/// and silently invalidating downstream reuse.
fn resolve_array_buffer_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
) -> Result<PointerValue<'ctx>, CodegenError> {
    // `mem::receiver_base_ptr` covers the Local/Param fast paths
    // plus the generic lower_expr fallback. For receiver shapes it
    // doesn't accept (e.g. an `IntValue`-shaped lower result), keep
    // the dedicated MEMSET_MEMCPY_RECV_NOT_PTR diagnostic so the
    // failure message still surfaces "expected a buffer pointer".
    match super::super::mem::receiver_base_ptr(cg, receiver, labels::LL_ARR_TMP) {
        Ok(p) => Ok(p),
        Err(_) => {
            let v = cg.lower_expr(receiver)?;
            match v {
                BasicValueEnum::PointerValue(p) => Ok(p),
                _ => Err(internal_err(msg::MEMSET_MEMCPY_RECV_NOT_PTR)),
            }
        }
    }
}

/// Compute `(start_byte_offset, byte_count)` for the range. Both
/// are emitted as runtime IR values — the offset is `lo *
/// sizeof(elem)`, the count is `(hi - lo) * sizeof(elem)` for
/// half-open ranges or `(hi - lo + 1) * sizeof(elem)` for inclusive.
///
/// Sema guarantees the bounds don't reference the induction local
/// (it's introduced in a scope below the range expression), so we
/// can lower them at the loop preheader without first registering
/// the induction phi.
fn compute_byte_extent<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    range: &HirRangeBinary,
    elem_size: IntValue<'ctx>,
    elem_storage_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<(IntValue<'ctx>, IntValue<'ctx>), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let lo_v = cg.lower_expr(&range.lo)?.into_int_value();
    let hi_v = cg.lower_expr(&range.hi)?.into_int_value();
    let lo_i64 = cg.mcg.builder.build_int_s_extend_or_bit_cast(
        lo_v,
        i64_ty,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let hi_i64 = cg.mcg.builder.build_int_s_extend_or_bit_cast(
        hi_v,
        i64_ty,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let count = cg
        .mcg
        .builder
        .build_int_sub(hi_i64, lo_i64, labels::LL_ARR_FILL_COUNT_I64)?;
    let count = if range.inclusive {
        let one = i64_ty.const_int(1, false);
        cg.mcg
            .builder
            .build_int_add(count, one, labels::LL_ARR_FILL_COUNT_I64)?
    } else {
        count
    };
    // Fast path: when both `lo`/`count` and `sizeof(elem)` are known
    // at codegen time, fold `lo * sizeof` and `count * sizeof` to a
    // literal i64 instead of emitting `mul (i64 ptrtoint sizeof, ...)`
    // which only resolves at -O1+ via instcombine. Saves IR noise + a
    // measurable amount of compile time on the for-of-range memset
    // idiom at -O0.
    if let Some(s) = super::super::aggregates::array::scalar_byte_size(elem_storage_ty) {
        if let (Some(lo_const), Some(count_const)) = (
            lo_i64.get_zero_extended_constant(),
            count.get_zero_extended_constant(),
        ) {
            let start = i64_ty.const_int(lo_const.saturating_mul(s), false);
            let total = i64_ty.const_int(count_const.saturating_mul(s), false);
            return Ok((start, total));
        }
    }
    let start_offset_bytes =
        cg.mcg
            .builder
            .build_int_mul(lo_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    let total_bytes = cg
        .mcg
        .builder
        .build_int_mul(count, elem_size, labels::LL_ARR_FILL_BYTES)?;
    Ok((start_offset_bytes, total_bytes))
}

/// `true` when `v` is a constant integer whose value is `0`.
/// Used to skip emitting an `arr + 0*size` GEP when the range
/// starts at zero (the common case — `0..N`). Saves an instruction
/// and matches what the source code intuitively expects.
fn is_zero_constant<'ctx>(v: IntValue<'ctx>) -> bool {
    if !v.is_const() {
        return false;
    }
    matches!(v.get_zero_extended_constant(), Some(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirType};

    fn lit(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    /// BUG-5: a non-byte-replicable `i32` constant must NOT match the
    /// memset idiom — `try_extract_byte_from_hir` returns `None`
    /// without emitting any IR (the caller no longer lowers `value`).
    #[test]
    fn non_replicable_i32_returns_none() {
        // 0x12345678 has 4 distinct bytes → not byte-replicable.
        let e = lit(HirExprKind::IntLiteral(0x12345678), HirType::I32);
        assert_eq!(try_extract_byte_from_hir(&e, &HirType::I32), None);
    }

    /// Replicable cases the previous LLVM-side check accepted must
    /// keep returning the right byte.
    #[test]
    fn replicable_i32_returns_byte() {
        // 0x01010101 → all bytes 0x01.
        let e = lit(HirExprKind::IntLiteral(0x01010101), HirType::I32);
        assert_eq!(try_extract_byte_from_hir(&e, &HirType::I32), Some(0x01));
        // Zero is trivially replicable for any width.
        let z = lit(HirExprKind::IntLiteral(0), HirType::I64);
        assert_eq!(try_extract_byte_from_hir(&z, &HirType::I64), Some(0));
        // 0xFF on i8.
        let neg1 = lit(HirExprKind::IntLiteral(-1), HirType::I8);
        assert_eq!(try_extract_byte_from_hir(&neg1, &HirType::I8), Some(0xFF));
    }

    #[test]
    fn bool_literal_is_replicable() {
        let t = lit(HirExprKind::BoolLiteral(true), HirType::Bool);
        assert_eq!(try_extract_byte_from_hir(&t, &HirType::Bool), Some(1));
        let f = lit(HirExprKind::BoolLiteral(false), HirType::Bool);
        assert_eq!(try_extract_byte_from_hir(&f, &HirType::Bool), Some(0));
    }

    #[test]
    fn null_literal_is_replicable_zero() {
        let n = lit(HirExprKind::NullLiteral, HirType::I64);
        assert_eq!(try_extract_byte_from_hir(&n, &HirType::I64), Some(0));
    }

    /// Non-literal expressions (locals, calls, arith) must be rejected
    /// at the HIR level — earlier versions lowered them anyway and
    /// left orphan IR when the byte check then failed.
    #[test]
    fn non_literal_expression_returns_none() {
        let local = lit(HirExprKind::Local(axle_hir::LocalId::new(0)), HirType::I32);
        assert_eq!(try_extract_byte_from_hir(&local, &HirType::I32), None);
    }
}

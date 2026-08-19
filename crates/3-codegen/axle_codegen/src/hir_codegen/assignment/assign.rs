//! `target = value` and compound (`+=`, `-=`, …) lowering.
//!
//! Shares the cache-refresh / arithmetic-dispatch helpers with
//! [`super::inc_dec`] — the helpers live here because `assign` and
//! `compound` are the primary callers and `inc_dec` is the
//! single-step special case.

use super::lvalue::lvalue_ptr;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::optimization::tbaa;
use crate::hir_codegen::{HeapPtrSlot, ProgramCodegen};
use crate::labels;
use axle_hir::{ArithOp, BitOp, CompoundOp, HirExpr, HirLValue, HirType};
use inkwell::values::{BasicValueEnum, FloatValue, InstructionValue, IntValue, PointerValue};

/// Lower `target = value`: resolve the lvalue pointer, coerce the RHS
/// to the slot width (and `Bool`→`i8` array-storage shape), store, then
/// refresh the load / DSE / GEP-forwarding caches. Returns the assigned
/// value so `=` reads as an expression.
pub(in crate::hir_codegen) fn assign<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    value: &HirExpr,
    target_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // A field whose child lives inside its parent has no pointer slot to store
    // into: the write *is* the construction. Decided before the lvalue is
    // resolved, because the two paths want the same GEP for opposite reasons —
    // one to store through, one to build in.
    if let HirLValue::Field {
        receiver,
        index,
        origin,
    } = target
    {
        if crate::hir_codegen::read::class::inlined_child(cg, *origin, *index).is_some() {
            return super::assign_into_inlined_field(cg, receiver, *index, *origin, value);
        }
    }
    let ptr = lvalue_ptr(cg, target)?;
    let v = cg.lower_expr(value)?;
    // Coerce to the slot width before store — sema accepts narrower
    // initialisers for wider slots (e.g. `let n : i64 = i32_param`),
    // but LLVM `store` needs an exact-width match.
    let v = coerce_numeric(cg, v, target_ty)?;
    // Widen `Bool` to its array storage shape (i8) when writing to an
    // array element so LLVM sees consecutive byte-wide stores and can
    // vectorise / memset / memcpy them.
    let stored = if crate::hir_codegen::array_storage::is_array_element_target(target) {
        crate::hir_codegen::array_storage::widen_to_storage(cg, v, target_ty)?
    } else {
        v
    };
    let store_inst = cg.typed_store(ptr, stored, target_ty)?;
    attach_field_tbaa_store(cg, target, store_inst)?;
    refresh_local_cache_after_store(cg, target, v);
    track_pending_store_for_dse(cg, target, store_inst);
    record_gep_store_forwarding(cg, target, ptr, stored);
    Ok(v)
}

/// Lower a compound assignment (`+=`, `|=`, …): resolve the lvalue
/// once, load the current value, apply `op` against the RHS, and store
/// the result back through the same pointer. Returns the combined value.
pub(in crate::hir_codegen) fn compound<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CompoundOp,
    target: &HirLValue,
    value: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Single `lvalue_ptr` call: any side effects in the target's
    // index / field path (e.g. `arr[f()] |= 1`) are evaluated once.
    let ptr = lvalue_ptr(cg, target)?;
    let is_array_elem = crate::hir_codegen::array_storage::is_array_element_target(target);
    // Load through the array's *storage* shape (`Bool` → i8) and narrow
    // back to the HIR shape (i1) so the read width matches what the slot
    // actually holds — read↔write must stay in lock-step on the storage
    // form (the invariant `assign` and `mem::index::read` already honour).
    // For every type whose storage == map (all but `Bool`),
    // `array_elem_storage_type` / `narrow_to_hir` are no-ops.
    let storage_ty = if is_array_elem {
        cg.mcg.type_mapper.array_elem_storage_type(result_ty)?
    } else {
        cg.mcg.type_mapper.map(result_ty)?
    };
    let loaded = cg.typed_load(storage_ty, ptr, result_ty, labels::LL_CPD_LOAD)?;
    attach_field_tbaa_load(cg, target, loaded)?;
    let current = crate::hir_codegen::array_storage::narrow_to_hir(cg, loaded, result_ty)?;
    // The load consumed the slot's most recent store, so it can no
    // longer be treated as a dead pending store. Without this the
    // upcoming compound store records a new pending store and erases
    // the init store this read depends on — the load would then read
    // uninitialised memory. `load_local` honours the same invariant;
    // a raw `typed_load` on a local pointer does not, so drop it here.
    if let Some(id) = target.as_local() {
        cg.drop_pending_local_store(id.0);
    }
    let rhs = cg.lower_expr(value)?;
    let combined = match op {
        CompoundOp::Arith(a) => apply_arith_op(cg, a, current, rhs, result_ty)?,
        CompoundOp::Bit(b) => apply_bit_op(cg, b, current, rhs, result_ty)?,
    };
    // Widen the result back to the storage shape (i1 → i8 for `bool[]`)
    // before the store so the byte-wide slot is fully written; the
    // forwarding cache is seeded with the same storage-shaped value the
    // read seeder expects to `narrow_to_hir`.
    let stored = if is_array_elem {
        crate::hir_codegen::array_storage::widen_to_storage(cg, combined, result_ty)?
    } else {
        combined
    };
    let store_inst = cg.typed_store(ptr, stored, result_ty)?;
    attach_field_tbaa_store(cg, target, store_inst)?;
    refresh_local_cache_after_store(cg, target, combined);
    track_pending_store_for_dse(cg, target, store_inst);
    record_gep_store_forwarding(cg, target, ptr, stored);
    Ok(combined)
}

/// Bit-family counterpart of [`apply_arith_op`]. Mirrors the dispatch
/// in `crate::hir_codegen::ops::bit` so a `Compound { op: Bit(_) }` lowers
/// to the same LLVM instruction as a stand-alone `BitBinary` —
/// without re-walking the target.
fn apply_bit_op<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: BitOp,
    lhs: BasicValueEnum<'ctx>,
    rhs: BasicValueEnum<'ctx>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lhs = coerce_numeric(cg, lhs, result_ty)?;
    let rhs = coerce_numeric(cg, rhs, result_ty)?;
    // Defence in depth for the "sema decides, codegen reads" contract:
    // sema's compound bitwise gate rejects non-integer operands (E0001),
    // so by the time we get here both sides are integers. Extract through
    // a typed guard rather than `into_int_value()` — the latter panics
    // inside inkwell on a `FloatValue`, which would crash the compiler
    // (CONV-021/023) if the gate ever regressed.
    let l = expect_int(lhs)?;
    let r = expect_int(rhs)?;
    // `x >>= n` must select the same instruction `x = x >> n` does, and that
    // is the shifted value's signedness. `result_ty` is the target's type,
    // which for a compound assignment *is* the left operand — the witness
    // `HirBitBinary::signedness` carries on the stand-alone path. Both sides
    // read it through `HirType::scalar_signedness`, the single producer, so
    // the two paths cannot drift onto different opcodes.
    let signed = result_ty.scalar_signedness().is_signed();
    let out: IntValue<'ctx> = match op {
        BitOp::And => cg.ir().and(l, r, labels::LL_AND)?,
        BitOp::Or => cg.ir().or(l, r, labels::LL_OR)?,
        BitOp::Xor => cg.ir().xor(l, r, labels::LL_XOR)?,
        BitOp::Shl => cg.ir().left_shift(l, r, labels::LL_SHL)?,
        BitOp::Shr => {
            let label = if signed {
                labels::LL_ASHR
            } else {
                labels::LL_LSHR
            };
            cg.ir().right_shift(l, r, signed, label)?
        }
        BitOp::Ushr => cg.ir().right_shift(l, r, false, labels::LL_LSHR)?,
    };
    Ok(out.into())
}

/// Extract an [`IntValue`] from a coerced operand, returning a typed
/// `internal_err` instead of panicking when the value is not an integer.
/// Replaces a raw `into_int_value()` on the compound-bit path so a
/// regression of sema's bitwise gate surfaces as a propagated diagnostic
/// (the unwind of an inkwell panic could otherwise cross the FFI
/// boundary).
fn expect_int<'ctx>(v: BasicValueEnum<'ctx>) -> Result<IntValue<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::IntValue(iv) => Ok(iv),
        _ => Err(internal_err(msg::COMPOUND_BIT_NON_INTEGER)),
    }
}

/// Refine a field store's flat `!tbaa` into its path-aware field tag,
/// so LLVM can prove a write to `obj.x` does not alias a load of
/// `obj.y` (distinct fields of the same struct) and reorder / vectorise
/// across it. No-op for a non-`Field` target or a struct that is not
/// fully describable as single-slot scalar/pointer fields — the flat
/// tag `typed_store` already stamped stands, staying conservatively
/// sound. Shared by `assign` / `compound` / `super::inc_dec`.
pub(super) fn attach_field_tbaa_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    store_inst: InstructionValue<'ctx>,
) -> Result<(), CodegenError> {
    if let HirLValue::Field { index, origin, .. } = target {
        if let Some(plan) = tbaa::field_tbaa_plan(cg, *origin, *index) {
            cg.mcg
                .tbaa
                .attach_field_store(cg.context, store_inst, &plan)?;
        }
    }
    Ok(())
}

/// Read-side counterpart of [`attach_field_tbaa_store`]: refine the flat
/// `!tbaa` on a field load (the read half of a `+=` / `++` RMW on
/// `obj.field`) into its path-aware field tag. Same describability
/// guard, same conservative fallback.
pub(super) fn attach_field_tbaa_load<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    loaded: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    if let HirLValue::Field { index, origin, .. } = target {
        if let Some(plan) = tbaa::field_tbaa_plan(cg, *origin, *index) {
            cg.mcg.tbaa.attach_field_load(cg.context, loaded, &plan)?;
        }
    }
    Ok(())
}

/// Feed the GEP store-forwarding cache after a write through
/// `target`. Three cases:
///
/// * `Index { ... }` — the canonical case. Records `value` against
///   `ptr` so a subsequent `arr[i]` read of the same SSA pointer in
///   the same block forwards instead of reloading.
/// * `Field { ... }` / `Deref(...)` — the write may alias an
///   address we've cached through an `arr[i]` GEP (e.g. a struct
///   field that overlaps a heap-array slot, or `*p = x` where `p`
///   was synthesised from `&arr[i]`). Without alias analysis we
///   can't prove non-aliasing, so the cache is conservatively
///   cleared.
/// * `Local` / `Param` — writes the alloca slot of a local /
///   parameter, never an indexed-into heap address. The
///   `local_load_cache` and `heap_ptr_cache` paths already track
///   those slots; the GEP value cache is unaffected.
///
/// `value` is the storage-shaped value actually written to memory
/// (post `widen_to_storage`). Read-side consumers run it back
/// through `narrow_to_hir` to recover the HIR shape.
///
/// Shared with `super::inc_dec` (`arr[i]++` writes through the same
/// GEP and must keep the cache coherent — otherwise a subsequent
/// `arr[i]` read in the same block would forward a stale value).
pub(super) fn record_gep_store_forwarding<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    ptr: PointerValue<'ctx>,
    value: BasicValueEnum<'ctx>,
) {
    match target {
        HirLValue::Index { .. } => cg.record_gep_value(ptr, value),
        HirLValue::Field { .. } | HirLValue::Deref(_) => cg.invalidate_all_gep_values(),
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
    }
}

/// Refresh the per-block load cache after writing to `target`.
///
/// For `HirLValue::Local`, the value we just stored is exactly what
/// a subsequent read of the same local in the same block must
/// observe — record it directly so the next `load_local(id)` is a
/// cache hit instead of an `alloca` reload. This is store-forwarding
/// at the codegen level: at -O1+ mem2reg + GVN produce the same
/// shape, but at -O0 the unoptimised IR pays a load+store+load on
/// every `x = x + 1` style update. Dropping the second load matters
/// most in tight inner loops (rolling hash, accumulators, induction
/// counters that don't fit the for-of phi shape).
///
/// The heap-pointer cache for the same slot is **invalidated** in
/// the same call: `arr = otherArr` rebinds the buffer pointer, so
/// any cached `arr[i]` base pointer is stale. Caching the new
/// pointer would also be sound — the stored value *is* the new
/// buffer for pointer-typed locals — but it would mean threading
/// the pointer-typed `BasicValueEnum` through a narrow channel for
/// little gain in practice. Pessimistic invalidation keeps the
/// rule simple.
///
/// `Field` / `Deref` writes can mutate a by-value struct stored
/// inline in a local's slot (`p.x = …` stores into `p`'s own alloca),
/// so the whole-struct value cached for that local is stale: they
/// clear the load cache. `Index` writes mutate the pointed-to buffer
/// rather than the receiver local's own value, so they keep their
/// GEP-forwarding path. Other aliasing concerns (call clobbers,
/// `&local`) conservatively full-clear the cache elsewhere; only the
/// single-local store here forwards the written value.
pub(super) fn refresh_local_cache_after_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    new_value: BasicValueEnum<'ctx>,
) {
    match target {
        HirLValue::Local(id) => {
            // Local stores never go through the array-element widening
            // (`is_array_element_target` returns false for `Local`), so
            // `new_value` matches the alloca's HIR-typed shape and is
            // safe to feed back into `load_local`.
            cg.record_local_load(id.0, new_value);
            cg.invalidate_heap_ptr(HeapPtrSlot::Local(id.0));
        }
        HirLValue::Param(id) => {
            // `load_param` doesn't currently consult the load cache,
            // but a heap-pointer-typed param assigned through a
            // mutable param slot still must drop the cached buffer
            // pointer.
            cg.invalidate_heap_ptr(HeapPtrSlot::Param(id.0));
        }
        // A field / deref write can mutate a by-value struct held
        // inline in a local's slot, so the whole-struct value cached
        // for that local is stale. Without alias analysis to pinpoint
        // the receiver local, drop the load cache wholesale — the next
        // read reloads the mutated slot.
        HirLValue::Field { .. } | HirLValue::Deref(_) => cg.clear_local_load_cache(),
        HirLValue::Index { .. } | HirLValue::Error => {}
    }
}

/// Register `store_inst` with the per-block dead-store tracker when
/// the target is a `Local` — the tracker erases any prior pending
/// store to the same slot.
pub(super) fn track_pending_store_for_dse<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    store_inst: inkwell::values::InstructionValue<'ctx>,
) {
    if let Some(id) = target.as_local() {
        cg.record_pending_local_store(id.0, store_inst);
    }
}

/// Apply an `ArithOp` to two same-typed scalar values, dispatching
/// on `result_ty` to pick float vs signed-int LLVM ops. Shared by
/// `compound` and `inc_dec` so the float/int dispatch table only
/// lives in one place — adding a new ArithOp variant fails to
/// compile in both call sites at once.
///
/// Both operands are coerced to `result_ty` before dispatch so a
/// compound like `n_i64 += i32_literal` doesn't feed mismatched
/// widths to `build_int_signed_div` (which is invalid LLVM IR).
pub(super) fn apply_arith_op<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: BasicValueEnum<'ctx>,
    rhs: BasicValueEnum<'ctx>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // SIMD compound (`v += w`, `v /= w`): route through the shared
    // vector path so the lane-wise division guard and the lane's own
    // signedness apply exactly as for a stand-alone
    // `v + w`. `coerce_numeric` is a no-op on `Vec` and the scalar
    // `into_int_value()` / `into_float_value()` extractions below would
    // panic inside inkwell on a `VectorValue`, so this branch must come
    // first.
    if let HirType::Vec { elem, .. } = result_ty {
        return crate::hir_codegen::ops::arith_vector(
            cg,
            op,
            lhs,
            rhs,
            elem.scalar_signedness().is_signed(),
        );
    }
    let lhs = coerce_numeric(cg, lhs, result_ty)?;
    let rhs = coerce_numeric(cg, rhs, result_ty)?;
    if result_ty.is_float() {
        // Delegate to the standalone float path so the divisor-zero
        // guard (and FpMode stamping) fires on compound `x /= y` too;
        // the shared helper owns the canonical per-op label.
        let l = expect_float(lhs)?;
        let r = expect_float(rhs)?;
        let out = crate::hir_codegen::ops::arith_float(cg, op, l, r)?;
        Ok(out.into())
    } else {
        // Delegate to the standalone arith path so the signed-div /
        // signed-rem guard fires on compound `x /= y` too; the shared
        // helper owns the canonical per-op label. A compound target
        // carries no per-node signedness stamp, and every current scalar
        // is signed, so the signed witness matches the standalone path.
        let l = expect_arith_int(lhs)?;
        let r = expect_arith_int(rhs)?;
        // A compound target carries no per-node `div_guard` stamp, so the
        // signed-div / -rem guard always fires on `x /= y` / `x %= y`.
        let out = crate::hir_codegen::ops::arith_int(
            cg,
            op,
            l,
            r,
            axle_hir::ScalarSignedness::Signed,
            crate::hir_codegen::ops::SignedDivGuard::Emit,
        )?;
        Ok(out.into())
    }
}

/// Extract an [`IntValue`] on the integer arith path, returning a typed
/// `internal_err` instead of panicking when the coerced operand is not
/// an integer. The `Vec` result type is routed to `arith_vector`
/// upstream, so this only catches an unexpected LLVM shape rather than a
/// regressed sema gate.
fn expect_arith_int<'ctx>(v: BasicValueEnum<'ctx>) -> Result<IntValue<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::IntValue(iv) => Ok(iv),
        _ => Err(internal_err(msg::COMPOUND_ARITH_NON_INTEGER)),
    }
}

/// Extract a [`FloatValue`] on the float arith path, returning a typed
/// `internal_err` instead of panicking when the coerced operand is not a
/// float. Mirrors [`expect_arith_int`] so neither scalar path can crash
/// inkwell on an unexpected LLVM shape.
fn expect_float<'ctx>(v: BasicValueEnum<'ctx>) -> Result<FloatValue<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::FloatValue(fv) => Ok(fv),
        _ => Err(internal_err(msg::COMPOUND_ARITH_NON_FLOAT)),
    }
}

#[cfg(test)]
mod typed_guard_tests {
    use super::{expect_arith_int, expect_float};
    use inkwell::context::Context;
    use inkwell::values::BasicValueEnum;

    /// The integer arith guard accepts a scalar `IntValue`.
    #[test]
    fn test_expect_arith_int_accepts_int_value() {
        let ctx = Context::create();
        let v: BasicValueEnum = ctx.i32_type().const_int(7, false).into();
        assert!(expect_arith_int(v).is_ok());
    }

    /// A `VectorValue` on the integer arith path is rejected as a typed
    /// internal error rather than panicking inside inkwell — the regression
    /// guard for the `v += w` compound-vector crash.
    #[test]
    fn test_expect_arith_int_rejects_vector_value() {
        let ctx = Context::create();
        let vec_ty = ctx.i32_type().vec_type(4);
        let v: BasicValueEnum = vec_ty.const_zero().into();
        assert!(
            expect_arith_int(v).is_err(),
            "a vector operand on the scalar int path must surface a typed error, not panic"
        );
    }

    /// The float arith guard accepts a scalar `FloatValue`.
    #[test]
    fn test_expect_float_accepts_float_value() {
        let ctx = Context::create();
        let v: BasicValueEnum = ctx.f64_type().const_float(1.5).into();
        assert!(expect_float(v).is_ok());
    }

    /// A non-float operand on the float arith path is a typed error, never
    /// an inkwell panic.
    #[test]
    fn test_expect_float_rejects_int_value() {
        let ctx = Context::create();
        let v: BasicValueEnum = ctx.i32_type().const_int(3, false).into();
        assert!(expect_float(v).is_err());
    }
}

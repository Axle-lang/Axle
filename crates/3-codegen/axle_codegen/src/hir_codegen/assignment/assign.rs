//! `target = value` and compound (`+=`, `-=`, …) lowering.
//!
//! Shares the cache-refresh / arithmetic-dispatch helpers with
//! [`super::inc_dec`] — the helpers live here because `assign` and
//! `compound` are the primary callers and `inc_dec` is the
//! single-step special case.

use super::after_store::{
    attach_field_tbaa_load, attach_field_tbaa_store, record_gep_store_forwarding,
    refresh_local_cache_after_store, track_pending_store_for_dse,
};
use super::lvalue::lvalue_ptr;
use super::store_shape::{reconcile_store_shape, StoreShape};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::coerce_enum_boundary;
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{ArithOp, BitOp, CompoundOp, HirExpr, HirLValue, HirType};
use inkwell::values::{BasicValueEnum, FloatValue, IntValue};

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
    let addr = lvalue_ptr(cg, target)?;
    let v = cg.lower_expr(value)?;
    // A `Unit` value written into a slot that holds something else is the shape
    // a **diverging** arm takes: the arm is typed `Unit` *because* every path
    // out of it left, and the desugar still emits the assignment so both arms
    // of a `catch` have one shape. The store cannot run and what it stores
    // cannot be read — but it is emitted, so it is given the slot's own zero
    // instead of the `Unit` placeholder's `i8`. An untyped dead store reads
    // exactly like a live one that is wrong.
    //
    // Measured against the **address**, not against `target_ty`: for this shape
    // sema stamps the assignment with the arm's type rather than the target's,
    // so `seen = <diverging arm>` on an `i32` local arrives claiming `Unit` on
    // both sides while the slot holds an `i32`. The binding's own declared type
    // is what the slot was made from, and that is what the address reports.
    // Ledger §46.
    let v = if matches!(value.ty, axle_hir::HirType::Unit) && v.get_type() != addr.holds() {
        cg.zero_of(addr.holds())
    } else {
        v
    };
    // Coerce to the slot width before store — sema accepts narrower
    // initialisers for wider slots (e.g. `let n : i64 = i32_param`),
    // but LLVM `store` needs an exact-width match.
    let v = coerce_numeric(cg, v, target_ty)?;
    // A variant literal is a bare tag; an enum-typed slot holds the
    // single-field `%T.<Enum>` wrapper. `enum_boundary`'s own contract is that
    // the wrap runs *wherever a bare tag crosses into a wrapper-typed
    // position*, and a store into such a slot is one — it was covered at a
    // call argument and a return slot and not here, so the tag was written at
    // the wrapper's offset 0 and read back by a layout coincidence rather than
    // by a type.
    let v = coerce_enum_boundary(cg, target_ty, v)?;
    // Widen `Bool` to its array storage shape (i8) when writing to an
    // array element so LLVM sees consecutive byte-wide stores and can
    // vectorise / memset / memcpy them.
    let stored = if crate::hir_codegen::array_storage::is_array_element_target(target) {
        crate::hir_codegen::array_storage::widen_to_storage(cg, v, target_ty)?
    } else {
        v
    };
    let store_inst = match reconcile_store_shape(cg, addr, stored)? {
        StoreShape::Fits(v) => cg.typed_store(addr, v, target_ty)?,
        // §46: no conversion is honest for this one, and the program's
        // behaviour today rests on the bytes it writes. Emitted through the
        // unchecked store so the exception is visible here rather than hidden
        // in a predicate that quietly widens what the checked one accepts.
        StoreShape::PromotedArrayRebind(v) => {
            let inst = cg.ir().store(addr.ptr(), v)?;
            cg.mcg.tbaa.attach_store(cg.context, inst, target_ty)?;
            inst
        }
    };
    attach_field_tbaa_store(cg, target, store_inst)?;
    refresh_local_cache_after_store(cg, target, v);
    track_pending_store_for_dse(cg, target, store_inst);
    record_gep_store_forwarding(cg, target, addr.ptr(), stored);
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
    let addr = lvalue_ptr(cg, target)?;
    let is_array_elem = crate::hir_codegen::array_storage::is_array_element_target(target);
    // The read width is the address's — for an element it is the *storage*
    // shape (`Bool` → i8) the `ElemGep` was computed through, which is what
    // read↔write staying in lock-step means. Deriving it a second time here
    // was two answers to one question. `narrow_to_hir` below still takes the
    // value back to the HIR shape (i8 → i1), which is the other half and asks
    // `result_ty`, not a width.
    let loaded = cg.typed_load(addr, result_ty, labels::LL_CPD_LOAD)?;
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
    let store_inst = cg.typed_store(addr, stored, result_ty)?;
    attach_field_tbaa_store(cg, target, store_inst)?;
    refresh_local_cache_after_store(cg, target, combined);
    track_pending_store_for_dse(cg, target, store_inst);
    record_gep_store_forwarding(cg, target, addr.ptr(), stored);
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
fn expect_int(v: BasicValueEnum) -> Result<IntValue, CodegenError> {
    match v {
        BasicValueEnum::IntValue(iv) => Ok(iv),
        _ => Err(internal_err(msg::COMPOUND_BIT_NON_INTEGER)),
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

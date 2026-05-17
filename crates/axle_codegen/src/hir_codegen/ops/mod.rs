//! HIR operator lowering — arith, cmp, bit, unary.
//!
//! Logic (`&&` / `||`) lives in a separate module because it
//! needs basic-block branching for short-circuit semantics.
//! Range produces a runtime value and is punted until the stdlib
//! wrappers land.

use super::numeric::{coerce_numeric, is_float, promote_pair};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{ArithOp, BitOp, CmpOp, HirExpr, HirType, UnaryOp};
use inkwell::values::{BasicValueEnum, FloatValue, IntValue};
use inkwell::{FloatPredicate, IntPredicate};

/// Lower an arithmetic binary op. Dispatches on whether both
/// operands are floats; integer ops use signed semantics.
///
/// Each operand is coerced to `result_ty` before the op so mixed-
/// width pairs like `1_i32 + 2_i64` (where sema widens the HIR node
/// to `I64` but the LHS lowers as `i32`) don't feed mismatched
/// widths to `build_int_add`.
///
/// Integer ops consult a per-block CSE cache keyed on
/// `(op, lhs_id, rhs_id)`: identical SSA operands and the same
/// operator produce identical SSA results, so reuse the previously
/// emitted instruction. Drops e.g. the three identical `(row-1)*50`
/// re-computations the AST shape produces in one Game-of-Life
/// neighbour walk. Float ops are intentionally skipped — see the
/// note on `arith_cache` in `EmitState`.
pub(super) fn arith<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_expr(lhs)?;
    let r = cg.lower_expr(rhs)?;
    let l = coerce_numeric(cg, l, result_ty)?;
    let r = coerce_numeric(cg, r, result_ty)?;
    if is_float(result_ty) {
        let lf = l.into_float_value();
        let rf = r.into_float_value();
        Ok(arith_float(cg, op, lf, rf)?.into())
    } else {
        let li = l.into_int_value();
        let ri = r.into_int_value();
        if let Some(hit) = lookup_int_arith_cache(cg, op, li, ri) {
            return Ok(hit);
        }
        let out = arith_int(cg, op, li, ri)?;
        record_int_arith_cache(cg, op, li, ri, out.into());
        Ok(out.into())
    }
}

/// Try the per-block integer-arith cache for a `(op, lhs, rhs)`
/// triple. Returns `Some(V)` when the same triple was emitted
/// earlier in this basic block; `None` otherwise.
fn lookup_int_arith_cache<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: IntValue<'ctx>,
    rhs: IntValue<'ctx>,
) -> Option<BasicValueEnum<'ctx>> {
    cg.cached_arith(arith_cache_key(op, lhs, rhs))
}

/// Insert `result` into the per-block integer-arith cache under
/// the `(op, lhs, rhs)` key, so a subsequent identical triple in
/// the same block reuses the SSA value.
fn record_int_arith_cache<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: IntValue<'ctx>,
    rhs: IntValue<'ctx>,
    result: BasicValueEnum<'ctx>,
) {
    cg.record_arith(arith_cache_key(op, lhs, rhs), result);
}

/// Build the cache key from `(op, lhs, rhs)`. The op tag is the
/// enum's discriminant byte (centralised on
/// [`super::ArithCacheKey::op_tag`] so it lives next to the key
/// definition); the operand keys are SSA pointer-identity
/// (`LLVMValueRef as u64`).
fn arith_cache_key<'ctx>(
    op: ArithOp,
    lhs: IntValue<'ctx>,
    rhs: IntValue<'ctx>,
) -> super::ArithCacheKey {
    use inkwell::values::AsValueRef;
    super::ArithCacheKey::for_op(op, lhs.as_value_ref() as u64, rhs.as_value_ref() as u64)
}

fn arith_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    if matches!(op, ArithOp::Div | ArithOp::Mod) && !is_const_signed_div_safe(l, r) {
        emit_signed_div_guard(cg, l, r)?;
    }
    let b = &cg.mcg.builder;
    Ok(match op {
        ArithOp::Add => b.build_int_add(l, r, labels::LL_ADD)?,
        ArithOp::Sub => b.build_int_sub(l, r, labels::LL_SUB)?,
        ArithOp::Mul => b.build_int_mul(l, r, labels::LL_MUL)?,
        ArithOp::Div => b.build_int_signed_div(l, r, labels::LL_SDIV)?,
        ArithOp::Mod => b.build_int_signed_rem(l, r, labels::LL_SREM)?,
    })
}

/// `true` when the constant-folded values of `l` and `r` rule out
/// the two LLVM-`sdiv`/`srem` UB shapes:
///
/// - `r == 0` — division by zero (LLVM produces a poison value)
/// - `l == INT_MIN && r == -1` — signed overflow (same)
///
/// Returns `false` whenever the divisor is non-constant. When the
/// divisor is constant non-zero non-`-1`, both UB shapes are
/// impossible regardless of the dividend, so the guard is dead and
/// gets skipped — same conclusion clang/rustc reach. When the
/// divisor is `-1`, the dividend's value matters; we only skip if
/// the dividend is also a constant non-`INT_MIN`.
fn is_const_signed_div_safe<'ctx>(l: IntValue<'ctx>, r: IntValue<'ctx>) -> bool {
    let Some(rs) = r.get_sign_extended_constant() else {
        return false;
    };
    if rs == 0 {
        return false;
    }
    if rs != -1 {
        // Non-zero, non-(-1) divisor — neither UB shape can fire.
        return true;
    }
    // Divisor is -1: skip guard only if dividend is a known
    // non-INT_MIN constant.
    let (Some(ls), Some(rs)) = (
        l.get_sign_extended_constant(),
        r.get_sign_extended_constant(),
    ) else {
        return false;
    };
    if rs == 0 {
        return false;
    }
    let width = l.get_type().get_bit_width();
    let min = match width {
        8 => i8::MIN as i64,
        16 => i16::MIN as i64,
        32 => i32::MIN as i64,
        64 => i64::MIN,
        _ => return false,
    };
    !(ls == min && rs == -1)
}

/// Emit `if (r == 0 || (r == -1 && l == INT_MIN)) { abort; }`
/// before a signed-div / -rem so LLVM never sees the poison shape.
/// `axle_panic_msg` carries a specific diagnostic to stderr —
/// the user sees the actual cause instead of the generic
/// "unhandled exception at 0x0".
fn emit_signed_div_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;
    use inkwell::IntPredicate;

    let builder = &cg.mcg.builder;
    let int_ty = l.get_type();
    let zero = int_ty.const_zero();
    let neg_one = int_ty.const_all_ones();
    let width = int_ty.get_bit_width();
    // INT_MIN as a width-correct constant: 1 << (width - 1) sets the
    // sign bit and clears the rest. `const_int_arbitrary_precision`
    // would be cleaner but `const_int(0x8000…, false)` works for
    // every supported width and matches LLVM's IntegerType layout.
    let int_min_u64: u64 = if width >= 64 {
        1u64 << 63
    } else {
        1u64 << (width - 1)
    };
    let int_min = int_ty.const_int(int_min_u64, false);

    let r_is_zero =
        builder.build_int_compare(IntPredicate::EQ, r, zero, labels::LL_SDIV_GUARD_RZERO)?;
    let r_is_neg_one =
        builder.build_int_compare(IntPredicate::EQ, r, neg_one, labels::LL_SDIV_GUARD_RNEG1)?;
    let l_is_min =
        builder.build_int_compare(IntPredicate::EQ, l, int_min, labels::LL_SDIV_GUARD_LMIN)?;
    let overflow = builder.build_and(r_is_neg_one, l_is_min, labels::LL_SDIV_GUARD_OVF)?;
    let bad = builder.build_or(r_is_zero, overflow, labels::LL_SDIV_GUARD_BAD)?;

    // Shared `emit_runtime_guard` owns panic_bb / ok_bb /
    // cond_branch / position_at_end. This site only builds the
    // diagnostic condition.
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_SDIV_GUARD_PANIC,
        labels::LL_SDIV_GUARD_OK,
        labels::LL_SDIV_GUARD_ABORT,
        "signed division: divisor is zero or operands trigger \
         INT_MIN / -1 overflow",
    )
}

fn arith_float<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: FloatValue<'ctx>,
    r: FloatValue<'ctx>,
) -> Result<FloatValue<'ctx>, CodegenError> {
    let b = &cg.mcg.builder;
    let result = match op {
        ArithOp::Add => b.build_float_add(l, r, labels::LL_FADD)?,
        ArithOp::Sub => b.build_float_sub(l, r, labels::LL_FSUB)?,
        ArithOp::Mul => b.build_float_mul(l, r, labels::LL_FMUL)?,
        ArithOp::Div => b.build_float_div(l, r, labels::LL_FDIV)?,
        ArithOp::Mod => b.build_float_rem(l, r, labels::LL_FREM)?,
    };
    // Stamp the function's FpMode flag bundle on the freshly-built
    // float instruction.
    super::optimization::fast_math::apply_to_float(result, cg.state.bindings.current_fp_mode);
    Ok(result)
}

/// Lower a comparison. Always yields an `i1` (bool).
///
/// Both operands are promoted to a common numeric type through
/// `numeric::coerce_numeric` before dispatch, mirroring `arith` —
/// mixed pairs like `x == 1.5` (where `x: i32`) would otherwise
/// feed mismatched value kinds to inkwell.
pub(super) fn cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l_raw = cg.lower_expr(lhs)?;
    let r_raw = cg.lower_expr(rhs)?;
    // Pointer↔pointer / pointer↔null comparison: skip the numeric
    // coercion path entirely (it assumes both operands are int /
    // float) and emit `icmp eq/ne` directly on the pointer pair via
    // `ptrtoint`. Triggered by `q == null` and `q1 == q2` once the
    // strict null discipline let the comparison through sema.
    if matches!(l_raw, BasicValueEnum::PointerValue(_))
        || matches!(r_raw, BasicValueEnum::PointerValue(_))
    {
        return cmp_pointers(cg, op, l_raw, r_raw);
    }
    let common_ty = promote_pair(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
    let l = coerce_numeric(cg, l_raw, &common_ty)?;
    let r = coerce_numeric(cg, r_raw, &common_ty)?;
    if is_float(&common_ty) {
        let pred = match op {
            CmpOp::Eq => FloatPredicate::OEQ,
            CmpOp::NotEq => FloatPredicate::ONE,
            CmpOp::Less => FloatPredicate::OLT,
            CmpOp::LessEq => FloatPredicate::OLE,
            CmpOp::Greater => FloatPredicate::OGT,
            CmpOp::GreaterEq => FloatPredicate::OGE,
        };
        let cmp_result = cg.mcg.builder.build_float_compare(
            pred,
            l.into_float_value(),
            r.into_float_value(),
            labels::LL_FCMP,
        )?;
        // Float compares accept fast-math flags too; stamp via the
        // underlying instruction.
        if let Some(inst) = cmp_result.as_instruction() {
            super::optimization::fast_math::apply_to_instruction(
                inst,
                cg.state.bindings.current_fp_mode,
            );
        }
        Ok(cmp_result.into())
    } else {
        let pred = match op {
            CmpOp::Eq => IntPredicate::EQ,
            CmpOp::NotEq => IntPredicate::NE,
            CmpOp::Less => IntPredicate::SLT,
            CmpOp::LessEq => IntPredicate::SLE,
            CmpOp::Greater => IntPredicate::SGT,
            CmpOp::GreaterEq => IntPredicate::SGE,
        };
        Ok(cg
            .mcg
            .builder
            .build_int_compare(
                pred,
                l.into_int_value(),
                r.into_int_value(),
                labels::LL_ICMP,
            )?
            .into())
    }
}

/// Pointer comparison helper. `q == null`, `null != q`, and
/// `ptr_a == ptr_b` all route through here. We `ptrtoint i64` both
/// sides (well-defined under LLVM's pointer↔int rules for opaque
/// pointers) and emit a regular `icmp eq/ne`. Ordering ops are
/// rejected upstream — sema's `is_ordered` only accepts numeric /
/// char / unit, so a `<` between pointers can't reach this site.
fn cmp_pointers<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let pred = match op {
        CmpOp::Eq => IntPredicate::EQ,
        CmpOp::NotEq => IntPredicate::NE,
        // Ordering on pointers isn't accepted by sema (`is_ordered`
        // only accepts numeric / char / unit), so any ordered op
        // here is a sema/codegen drift. Fail loud with `Internal`
        // instead of silently coercing to `EQ` (which used to mask
        // sema bugs as wrong-but-not-crashing comparisons).
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => {
            return Err(internal_err(msg::CMP_POINTERS_ORDERED_UNSUPPORTED));
        }
    };
    let b = &cg.mcg.builder;
    // Fast path: when both operands are pointers, LLVM accepts `icmp eq ptr`
    // directly — no need to detour through ptrtoint + int icmp. Saves two
    // instructions per pointer comparison.
    if let (BasicValueEnum::PointerValue(lp), BasicValueEnum::PointerValue(rp)) = (l_raw, r_raw) {
        return Ok(b.build_int_compare(pred, lp, rp, labels::LL_ICMP)?.into());
    }
    let i64_ty = cg.context.i64_type();
    let li = match l_raw {
        BasicValueEnum::PointerValue(p) => b.build_ptr_to_int(p, i64_ty, labels::LL_PTR_TO_INT)?,
        BasicValueEnum::IntValue(i) => i,
        other => other.into_int_value(),
    };
    let ri = match r_raw {
        BasicValueEnum::PointerValue(p) => b.build_ptr_to_int(p, i64_ty, labels::LL_PTR_TO_INT)?,
        BasicValueEnum::IntValue(i) => i,
        other => other.into_int_value(),
    };
    Ok(b.build_int_compare(pred, li, ri, labels::LL_ICMP)?.into())
}

/// Lower a bitwise op. Shifts use arithmetic (signed) right.
pub(super) fn bit<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: BitOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_expr(lhs)?.into_int_value();
    let r = cg.lower_expr(rhs)?.into_int_value();
    let b = &cg.mcg.builder;
    Ok(match op {
        BitOp::And => b.build_and(l, r, labels::LL_AND)?.into(),
        BitOp::Or => b.build_or(l, r, labels::LL_OR)?.into(),
        BitOp::Xor => b.build_xor(l, r, labels::LL_XOR)?.into(),
        BitOp::Shl => b.build_left_shift(l, r, labels::LL_SHL)?.into(),
        BitOp::Shr => b.build_right_shift(l, r, true, labels::LL_ASHR)?.into(),
    })
}

pub(super) fn unary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: UnaryOp,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = cg.lower_expr(operand)?;
    let b = &cg.mcg.builder;
    Ok(match op {
        UnaryOp::Neg => {
            if is_float(result_ty) {
                let fneg = b.build_float_neg(v.into_float_value(), labels::LL_FNEG)?;
                super::optimization::fast_math::apply_to_float(
                    fneg,
                    cg.state.bindings.current_fp_mode,
                );
                fneg.into()
            } else {
                b.build_int_neg(v.into_int_value(), labels::LL_NEG)?.into()
            }
        }
        UnaryOp::LogicalNot => {
            // `!bool[i]` peephole: when the operand is the result of
            // a `trunc i8 → i1` (typical of indexing a `boolean[N]`
            // array), emit `icmp eq i8 V, 0` directly and skip the
            // intermediate `xor i1 …, true`. Same shape LLVM
            // instcombine reaches at -O1+.
            let int_v = v.into_int_value();
            if int_v.get_type().get_bit_width() == 1 {
                if let Some(inst) = int_v.as_instruction() {
                    use inkwell::values::InstructionOpcode;
                    if inst.get_opcode() == InstructionOpcode::Trunc {
                        if let Some(operand) = inst.get_operand(0) {
                            if let Some(src_basic) =
                                super::ctx::llvm_helpers::operand_value(operand)
                            {
                                let src_int = src_basic.into_int_value();
                                if src_int.get_type().get_bit_width() == 8 {
                                    let zero = src_int.get_type().const_zero();
                                    let cmp = b.build_int_compare(
                                        IntPredicate::EQ,
                                        src_int,
                                        zero,
                                        labels::LL_LNOT,
                                    )?;
                                    inst.erase_from_basic_block();
                                    return Ok(cmp.into());
                                }
                            }
                        }
                    }
                }
            }
            b.build_not(int_v, labels::LL_LNOT)?.into()
        }
        UnaryOp::BitNot => b.build_not(v.into_int_value(), labels::LL_BNOT)?.into(),
    })
}

#[cfg(test)]
mod tests;

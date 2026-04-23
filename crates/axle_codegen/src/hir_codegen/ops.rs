//! HIR operator lowering — arith, cmp, bit, unary.
//!
//! Logic (`&&` / `||`) lives in a separate module because it
//! needs basic-block branching for short-circuit semantics.
//! Range produces a runtime value and is punted until the stdlib
//! wrappers land.

use super::HirCodegen;
use crate::error::{internal_err, CodegenError};
use crate::labels;
use axle_hir::{ArithOp, BitOp, CmpOp, HirExpr, HirType, UnaryOp};
use inkwell::values::{BasicValueEnum, FloatValue, IntValue};
use inkwell::{FloatPredicate, IntPredicate};

/// Lower an arithmetic binary op. Dispatches on whether both
/// operands are floats; integer ops use signed semantics.
///
/// Audit E5 / BUG-CG-06: the old implementation called
/// `into_int_value()` / `into_float_value()` directly on operand LLVM
/// values, assuming they already matched `result_ty`. Combined with
/// sema widening (D3), `1_i32 + 2_i64` produces a HIR node typed
/// `I64` but LHS lowers as `i32` — the later `into_int_value()` then
/// fed mismatched widths to `build_int_add`, which panics with a
/// type-assertion failure. Coerce each operand to `result_ty` before
/// the op.
pub(super) fn arith<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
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
        Ok(arith_int(cg, op, li, ri)?.into())
    }
}

/// Widen / narrow a numeric operand so its LLVM type matches the
/// arithmetic result width. Handles:
/// * int → wider int (`sext`) or narrower int (`trunc`).
/// * int → float (`sitofp`).
/// * float → wider float (`fpext`) or narrower float (`fptrunc`).
/// Non-numeric operands are passed through unchanged — sema should
/// have rejected the op before we got here.
fn coerce_numeric<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let target_ll = cg.type_mapper.map(target)?;
    if v.get_type() == target_ll {
        return Ok(v);
    }
    let b = &cg.builder;
    match target {
        HirType::F32 | HirType::F64 => {
            let f_target = target_ll.into_float_type();
            match v {
                BasicValueEnum::IntValue(i) => Ok(b
                    .build_signed_int_to_float(i, f_target, labels::LL_SITOFP)?
                    .into()),
                BasicValueEnum::FloatValue(f) => {
                    let src_w = float_bits(f.get_type());
                    let dst_w = float_bits(f_target);
                    if src_w < dst_w {
                        Ok(b.build_float_ext(f, f_target, labels::LL_FPEXT)?.into())
                    } else {
                        Ok(b.build_float_trunc(f, f_target, labels::LL_FPTRUNC)?.into())
                    }
                }
                other => Err(internal_err(format!(
                    "arith coerce: non-numeric LLVM operand for float target: {:?}",
                    other.get_type()
                ))),
            }
        }
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64 => {
            let i_target = target_ll.into_int_type();
            let i = v.into_int_value();
            let src_w = i.get_type().get_bit_width();
            let dst_w = i_target.get_bit_width();
            if src_w < dst_w {
                Ok(b.build_int_s_extend(i, i_target, labels::LL_SEXT)?.into())
            } else {
                Ok(b.build_int_truncate(i, i_target, labels::LL_TRUNC)?.into())
            }
        }
        // Non-numeric target — leave untouched; the later `into_*_value`
        // dispatch will surface the mismatch.
        _ => Ok(v),
    }
}

fn float_bits(ty: inkwell::types::FloatType<'_>) -> u32 {
    // inkwell has no `get_bit_width` on FloatType; compare against
    // the known `f32_type` / `f64_type` singletons instead.
    let ctx = ty.get_context();
    if ty == ctx.f64_type() {
        64
    } else if ty == ctx.f32_type() {
        32
    } else {
        // Fallback for uncommon float widths (f16 / f128) — treat as
        // the size inkwell would report.
        ty.size_of().get_zero_extended_constant().unwrap_or(0) as u32 * 8
    }
}

fn arith_int<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let b = &cg.builder;
    Ok(match op {
        ArithOp::Add => b.build_int_add(l, r, labels::LL_ADD)?,
        ArithOp::Sub => b.build_int_sub(l, r, labels::LL_SUB)?,
        ArithOp::Mul => b.build_int_mul(l, r, labels::LL_MUL)?,
        ArithOp::Div => b.build_int_signed_div(l, r, labels::LL_SDIV)?,
        ArithOp::Mod => b.build_int_signed_rem(l, r, labels::LL_SREM)?,
    })
}

fn arith_float<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: FloatValue<'ctx>,
    r: FloatValue<'ctx>,
) -> Result<FloatValue<'ctx>, CodegenError> {
    let b = &cg.builder;
    Ok(match op {
        ArithOp::Add => b.build_float_add(l, r, labels::LL_FADD)?,
        ArithOp::Sub => b.build_float_sub(l, r, labels::LL_FSUB)?,
        ArithOp::Mul => b.build_float_mul(l, r, labels::LL_FMUL)?,
        ArithOp::Div => b.build_float_div(l, r, labels::LL_FDIV)?,
        ArithOp::Mod => b.build_float_rem(l, r, labels::LL_FREM)?,
    })
}

/// Lower a comparison. Always yields an `i1` (bool).
pub(super) fn cmp<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_expr(lhs)?;
    let r = cg.lower_expr(rhs)?;
    // Use the operand type to pick int vs float comparison.
    if is_float(&lhs.ty) {
        let pred = match op {
            CmpOp::Eq => FloatPredicate::OEQ,
            CmpOp::NotEq => FloatPredicate::ONE,
            CmpOp::Less => FloatPredicate::OLT,
            CmpOp::LessEq => FloatPredicate::OLE,
            CmpOp::Greater => FloatPredicate::OGT,
            CmpOp::GreaterEq => FloatPredicate::OGE,
        };
        Ok(cg
            .builder
            .build_float_compare(
                pred,
                l.into_float_value(),
                r.into_float_value(),
                labels::LL_FCMP,
            )?
            .into())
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

/// Lower a bitwise op. Shifts use arithmetic (signed) right.
pub(super) fn bit<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    op: BitOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = cg.lower_expr(lhs)?.into_int_value();
    let r = cg.lower_expr(rhs)?.into_int_value();
    let b = &cg.builder;
    Ok(match op {
        BitOp::And => b.build_and(l, r, labels::LL_AND)?.into(),
        BitOp::Or => b.build_or(l, r, labels::LL_OR)?.into(),
        BitOp::Xor => b.build_xor(l, r, labels::LL_XOR)?.into(),
        BitOp::Shl => b.build_left_shift(l, r, labels::LL_SHL)?.into(),
        BitOp::Shr => b.build_right_shift(l, r, true, labels::LL_ASHR)?.into(),
    })
}

pub(super) fn unary<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    op: UnaryOp,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = cg.lower_expr(operand)?;
    let b = &cg.builder;
    Ok(match op {
        UnaryOp::Neg => {
            if is_float(result_ty) {
                b.build_float_neg(v.into_float_value(), labels::LL_FNEG)?
                    .into()
            } else {
                b.build_int_neg(v.into_int_value(), labels::LL_NEG)?.into()
            }
        }
        UnaryOp::LogicalNot => b.build_not(v.into_int_value(), labels::LL_LNOT)?.into(),
        UnaryOp::BitNot => b.build_not(v.into_int_value(), labels::LL_BNOT)?.into(),
    })
}

fn is_float(ty: &HirType) -> bool {
    matches!(ty, HirType::F32 | HirType::F64)
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{
        ArithOp, CmpOp, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
        HirStmt, HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn int_lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn fn_with(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: axle_hir::FunctionId::new(0),
            name: name.into(),
            params: vec![],
            return_type: ret,
            body: HirBlock::new(stmts, Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    #[test]
    fn arith_add_compiles() {
        let ctx = Context::create();
        let add = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(axle_hir::HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(int_lit(2)),
                rhs: Box::new(int_lit(3)),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with("f", HirType::I32, vec![ret]));
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    #[test]
    fn cmp_less_than_compiles() {
        let ctx = Context::create();
        let cmp = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(int_lit(1)),
                rhs: Box::new(int_lit(2)),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(cmp)), Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with("f", HirType::Bool, vec![ret]));
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    #[test]
    fn bit_xor_compiles() {
        let ctx = Context::create();
        let xor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::BitBinary(axle_hir::HirBitBinary {
                op: axle_hir::BitOp::Xor,
                lhs: Box::new(int_lit(0xff)),
                rhs: Box::new(int_lit(0x0f)),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(xor)), Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with("f", HirType::I32, vec![ret]));
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    /// Audit E5 / BUG-CG-06 regression: `i32 + i64 → i64` must
    /// produce an `sext` on the LHS so both operands feed
    /// `build_int_add` at the same width. Pre-fix this triggered
    /// LLVM's type-assertion panic. Uses a parameter for the `i32`
    /// side so LLVM's constant folder can't collapse the `sext`
    /// away.
    #[test]
    fn arith_i32_plus_i64_sign_extends_lhs() {
        use axle_hir::{HirParameter, ParamId};
        let ctx = Context::create();
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(2),
        );
        let add = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(axle_hir::HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
        let mut f = fn_with("add64", HirType::I64, vec![ret]);
        f.params.push(HirParameter {
            id: ParamId::new(0),
            name: "a".into(),
            ty: HirType::I32,
            ownership: axle_ast::OwnershipKind::Borrowed,
            span: Span::dummy(),
        });
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
        let ir = m.print_to_string().to_string();
        assert!(
            ir.contains("sext"),
            "expected sext on i32 operand; IR was:\n{}",
            ir,
        );
    }

    /// `i32 + f64 → f64` must `sitofp` the integer operand so the
    /// add is `fadd`, not a type-mismatched `add`. Parameter trick
    /// same as above keeps the cast instruction out of the constant
    /// folder's reach.
    #[test]
    fn arith_int_plus_float_converts_int_to_float() {
        use axle_hir::{HirParameter, ParamId};
        let ctx = Context::create();
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F64,
            HirExprKind::FloatLiteral(1.5),
        );
        let add = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F64,
            HirExprKind::ArithBinary(axle_hir::HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
        let mut f = fn_with("addf", HirType::F64, vec![ret]);
        f.params.push(HirParameter {
            id: ParamId::new(0),
            name: "a".into(),
            ty: HirType::I32,
            ownership: axle_ast::OwnershipKind::Borrowed,
            span: Span::dummy(),
        });
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
        let ir = m.print_to_string().to_string();
        assert!(
            ir.contains("sitofp"),
            "expected sitofp on the i32 operand; IR was:\n{}",
            ir,
        );
        assert!(
            ir.contains("fadd"),
            "expected fadd (not add) once the int is widened; IR was:\n{}",
            ir,
        );
    }

    #[test]
    fn unary_neg_compiles() {
        let ctx = Context::create();
        let neg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Unary(axle_hir::HirUnaryExpr {
                op: axle_hir::UnaryOp::Neg,
                operand: Box::new(int_lit(5)),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(neg)), Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with("f", HirType::I32, vec![ret]));
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}

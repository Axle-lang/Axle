//! Stamp `signedness` on every `HirArithBinary`, `HirCmpBinary`, and
//! `HirCastExpr` from the operand type, so codegen picks the signed vs
//! unsigned integer instruction (`sdiv`/`udiv`, `S*`/`U*` predicates,
//! `sext`/`zext`, `sitofp`/`uitofp`) by reading a stamped field rather
//! than hard-coding the signed form — the scalar mirror of the vector
//! path's `HirType::Vec { signed }` ("sema decides, codegen reads",
//! CONV-001).
//!
//! The witness is a pure function of the operand type
//! ([`axle_hir::HirType::scalar_signedness`], the single producer):
//! arithmetic and comparison read their `unified_ty`, a cast reads its
//! **source** operand type. Every Axle scalar integer is signed today, so
//! the stamp resolves to `Signed` at every node and the emitted IR is
//! unchanged; the pass exists so that an unsigned scalar type, once added,
//! is honoured with no codegen edit.
//!
//! Runs in the analyses phase (after every transform that synthesises an
//! arithmetic / comparison / cast node — `const_fold`, `cse`, `licm`,
//! `auto_vectorize`, …), so those nodes are stamped too.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind, HirProgram};

/// Entry point — stamp every scalar op node in every function body.
pub(crate) fn run(program: &mut HirProgram) {
    let mut stamper = ScalarSignednessStamper;
    for f in program.functions.iter_mut() {
        stamper.visit_block(&mut f.body);
    }
}

/// Walks the canonical HIR and stamps the `signedness` witness on each
/// arithmetic / comparison / cast node. Descent is the canonical walk so
/// nested operands (`(a / b) < c`, a cast inside an arm) are reached
/// without a hand-rolled recursion.
struct ScalarSignednessStamper;

impl HirVisitMut for ScalarSignednessStamper {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        match &mut expr.kind {
            HirExprKind::ArithBinary(b) => {
                b.signedness = b.unified_ty.scalar_signedness();
            }
            HirExprKind::CmpBinary(b) => {
                b.signedness = b.unified_ty.scalar_signedness();
            }
            HirExprKind::Cast(c) => {
                // A cast's instruction selection keys off the *source*
                // signedness (sext/zext on widening, sitofp/uitofp on
                // int→float), so read the operand's type, not the target.
                // A `FloatToInt` reads its witness off the **target**: the
                // source is a float, whose signedness is the inert default,
                // and the choice at hand is `fptosi` against `fptoui`. Every
                // other cast reads the source, which is what decides `sext`
                // against `zext` and `sitofp` against `uitofp`. One field,
                // one job — *which signed/unsigned instruction* — rather than
                // one field naming an operand that is sometimes the wrong one.
                c.signedness = if c.kind == axle_hir::CastKind::FloatToInt {
                    c.to.scalar_signedness()
                } else {
                    c.expr.ty.scalar_signedness()
                };
            }
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, CastKind, CmpOp, HirArithBinary, HirCastExpr, HirCmpBinary, HirNodeId, HirType,
        ScalarSignedness,
    };

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn i64_lit(n: i128) -> Box<HirExpr> {
        Box::new(expr(HirType::I64, HirExprKind::IntLiteral(n)))
    }

    #[test]
    fn test_stamp_arith_signed_scalar_is_signed() {
        let mut e = expr(
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Div,
                lhs: i64_lit(6),
                rhs: i64_lit(2),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Unsigned,
            }),
        );
        ScalarSignednessStamper.visit_expr(&mut e);
        match e.kind {
            HirExprKind::ArithBinary(b) => assert_eq!(b.signedness, ScalarSignedness::Signed),
            _ => panic!("expected ArithBinary"),
        }
    }

    #[test]
    fn test_stamp_cmp_signed_scalar_is_signed() {
        let mut e = expr(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: i64_lit(1),
                rhs: i64_lit(2),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Unsigned,
            }),
        );
        ScalarSignednessStamper.visit_expr(&mut e);
        match e.kind {
            HirExprKind::CmpBinary(b) => assert_eq!(b.signedness, ScalarSignedness::Signed),
            _ => panic!("expected CmpBinary"),
        }
    }

    #[test]
    fn test_stamp_cast_reads_source_signedness() {
        let mut e = expr(
            HirType::I64,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(7))),
                to: HirType::I64,
                kind: CastKind::IntWidening,
                signedness: ScalarSignedness::Unsigned,
                narrowing_fit: Default::default(),
            }),
        );
        ScalarSignednessStamper.visit_expr(&mut e);
        match e.kind {
            HirExprKind::Cast(c) => assert_eq!(c.signedness, ScalarSignedness::Signed),
            _ => panic!("expected Cast"),
        }
    }
}

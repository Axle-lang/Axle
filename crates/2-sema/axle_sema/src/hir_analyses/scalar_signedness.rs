//! Stamp `signedness` on every `HirArithBinary`, `HirCmpBinary`,
//! `HirBitBinary` and `HirCastExpr` from the operand type, so codegen picks
//! the signed vs
//! unsigned integer instruction (`sdiv`/`udiv`, `S*`/`U*` predicates,
//! `sext`/`zext`, `sitofp`/`uitofp`) by reading a stamped field rather
//! than hard-coding the signed form — the scalar mirror of the vector
//! path's `HirType::Vec { signed }` ("sema decides, codegen reads",
//! CONV-001).
//!
//! The witness is a pure function of the operand type
//! ([`axle_hir::HirType::scalar_signedness`], the single producer):
//! arithmetic and comparison read their `unified_ty`, a cast reads its
//! **source** operand type. The stamp is load-bearing: `u8`…`u64` are
//! ordinary scalars, so a node this pass does not reach keeps the `Signed`
//! default and codegen sign-extends an unsigned value — the miscompile
//! `compile_pass/enums/unsigned_repr_widening.axle` holds.
//!
//! An `enum` operand is the one source whose type does not answer on its
//! own: `E::B as i32` reads a tag stored at the enum's **backing** width,
//! and `HirType::User(id)` says nothing about that width's signedness.
//! The declaration does — `enum E : u8` is checked against `0..=255` at
//! every variant — so the backing type's signedness is collected from the
//! type table here and stamped on the cast. Without it the widening reads
//! every tag as signed, and `E::B = 200` on a `u8` enum arrives as `-56`.
//!
//! Runs in the analyses phase (after every transform that synthesises an
//! arithmetic / comparison / cast node — `const_fold`, `cse`, `licm`,
//! `auto_vectorize`, …), so those nodes are stamped too.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    CastKind, HirExpr, HirExprKind, HirProgram, HirType, HirTypeDef, ScalarSignedness, TypeId,
};

/// Entry point — stamp every scalar op node in every function body.
pub(crate) fn run(program: &mut HirProgram) {
    // The enums' backing signedness, read before the bodies are borrowed
    // mutably. An enum's tag is stored at its backing width, so a cast off
    // one widens by that type's rule and not by `User(id)`'s default.
    let enum_backing: HashMap<TypeId, ScalarSignedness> = program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Enum { backing, .. } => Some((*id, backing.scalar_signedness())),
            _ => None,
        })
        .collect();
    let mut stamper = ScalarSignednessStamper { enum_backing };
    for f in program.functions.iter_mut() {
        stamper.visit_block(&mut f.body);
    }
}

/// Walks the canonical HIR and stamps the `signedness` witness on each
/// arithmetic / comparison / cast node. Descent is the canonical walk so
/// nested operands (`(a / b) < c`, a cast inside an arm) are reached
/// without a hand-rolled recursion.
struct ScalarSignednessStamper {
    enum_backing: HashMap<TypeId, ScalarSignedness>,
}

impl ScalarSignednessStamper {
    /// The signedness a cast off `ty` widens by: an enum's declared backing
    /// type, else the operand type's own answer.
    fn source_signedness(&self, ty: &axle_hir::HirType) -> ScalarSignedness {
        match ty {
            HirType::User(id) => self
                .enum_backing
                .get(id)
                .copied()
                .unwrap_or_else(|| ty.scalar_signedness()),
            _ => ty.scalar_signedness(),
        }
    }
}

impl HirVisitMut for ScalarSignednessStamper {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        match &mut expr.kind {
            HirExprKind::ArithBinary(b) => {
                b.signedness = b.unified_ty.scalar_signedness();
            }
            HirExprKind::CmpBinary(b) => {
                b.signedness = b.unified_ty.scalar_signedness();
            }
            HirExprKind::BitBinary(b) => {
                // The **left** operand, not a promoted join: a shift does not
                // promote (`u32 << i64_count` is a `u32`), and for `& | ^` a
                // signedness disagreement is E0037, so the left side answers
                // for both.
                b.signedness = b.lhs.ty.scalar_signedness();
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
                c.signedness = if c.kind == CastKind::FloatToInt {
                    c.to.scalar_signedness()
                } else {
                    self.source_signedness(&c.expr.ty)
                };
            }
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, BitOp, CastKind, CmpOp, HirArithBinary, HirBitBinary, HirCastExpr, HirCmpBinary,
        HirNodeId, HirType, ScalarSignedness,
    };

    use super::*;

    /// A stamper with no enum in scope — the shape every test below drives,
    /// since none of them casts off an enum.
    fn stamper() -> ScalarSignednessStamper {
        ScalarSignednessStamper {
            enum_backing: HashMap::new(),
        }
    }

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
                exactness: Default::default(),
            }),
        );
        stamper().visit_expr(&mut e);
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
        stamper().visit_expr(&mut e);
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
        stamper().visit_expr(&mut e);
        match e.kind {
            HirExprKind::Cast(c) => assert_eq!(c.signedness, ScalarSignedness::Signed),
            _ => panic!("expected Cast"),
        }
    }

    /// The shift's witness is the **left** operand, not a promotion of the
    /// two: a shift does not join, so `u32 << i64_count` is a `u32` and the
    /// count's type says nothing about the instruction.
    ///
    /// Reading a join here would make `u32 >> i64(1)` signed — an `ashr` on a
    /// value with no sign bit — which is the miscompile the stamp exists to
    /// prevent, reintroduced one level up.
    #[test]
    fn test_stamp_bit_reads_the_left_operand_not_the_count() {
        let mut e = expr(
            HirType::U32,
            HirExprKind::BitBinary(HirBitBinary {
                op: BitOp::Shr,
                lhs: Box::new(expr(HirType::U32, HirExprKind::IntLiteral(4_000_000_000))),
                rhs: i64_lit(1),
                signedness: ScalarSignedness::Signed,
            }),
        );
        stamper().visit_expr(&mut e);
        match e.kind {
            HirExprKind::BitBinary(b) => assert_eq!(b.signedness, ScalarSignedness::Unsigned),
            _ => panic!("expected BitBinary"),
        }
    }

    /// The same reading in the other direction: a signed left operand stays
    /// signed however the count is typed. A stamp that read the *right* side
    /// would flip this one and pass the test above.
    #[test]
    fn test_stamp_bit_signed_left_operand_stays_signed() {
        let mut e = expr(
            HirType::I32,
            HirExprKind::BitBinary(HirBitBinary {
                op: BitOp::Shr,
                lhs: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(-8))),
                rhs: Box::new(expr(HirType::U32, HirExprKind::IntLiteral(1))),
                signedness: ScalarSignedness::Unsigned,
            }),
        );
        stamper().visit_expr(&mut e);
        match e.kind {
            HirExprKind::BitBinary(b) => assert_eq!(b.signedness, ScalarSignedness::Signed),
            _ => panic!("expected BitBinary"),
        }
    }

    /// A vector shift reads its lane: `u32x8 >> n` is logical exactly as
    /// `u32 >> n` is, so the stamp on an unsigned-lane left operand is
    /// `Unsigned`.
    #[test]
    fn test_stamp_bit_on_unsigned_lane_vector_is_unsigned() {
        let ty = HirType::Vec {
            elem: Box::new(HirType::U32),
            lanes: 8,
        };
        let mut e = expr(
            ty.clone(),
            HirExprKind::BitBinary(HirBitBinary {
                op: BitOp::Shr,
                lhs: Box::new(expr(
                    ty.clone(),
                    HirExprKind::Local(axle_hir::LocalId::new(0)),
                )),
                rhs: Box::new(expr(ty, HirExprKind::Local(axle_hir::LocalId::new(1)))),
                signedness: ScalarSignedness::Signed,
            }),
        );
        stamper().visit_expr(&mut e);
        match e.kind {
            HirExprKind::BitBinary(b) => assert_eq!(b.signedness, ScalarSignedness::Unsigned),
            _ => panic!("expected BitBinary"),
        }
    }

    /// A `FloatToInt` has no signedness on its source — a float's is the inert
    /// default — so its witness comes from the **target**, which is what picks
    /// `fptosi` against `fptoui`.
    ///
    /// Reading the source here would answer `Signed` for `f64 as u32` and
    /// clamp a negative input to `INT_MIN`, handing an unsigned slot the
    /// largest value there is instead of zero.
    #[test]
    fn test_stamp_float_to_int_reads_the_target_not_the_source() {
        let mut e = expr(
            HirType::U32,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(expr(HirType::F64, HirExprKind::IntLiteral(1))),
                to: HirType::U32,
                kind: CastKind::FloatToInt,
                narrowing_fit: Default::default(),
                signedness: ScalarSignedness::Signed,
            }),
        );
        stamper().visit_expr(&mut e);
        match e.kind {
            HirExprKind::Cast(c) => assert_eq!(c.signedness, ScalarSignedness::Unsigned),
            _ => panic!("expected Cast"),
        }
    }

    /// And every other cast still reads the source. `u32 as i64` widens with
    /// `zext` because the *value being widened* has no sign bit — the target
    /// being signed does not put one there.
    #[test]
    fn test_stamp_int_widening_reads_the_source_not_the_target() {
        let mut e = expr(
            HirType::I64,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(expr(HirType::U32, HirExprKind::IntLiteral(4_000_000_000))),
                to: HirType::I64,
                kind: CastKind::IntWidening,
                narrowing_fit: Default::default(),
                signedness: ScalarSignedness::Signed,
            }),
        );
        stamper().visit_expr(&mut e);
        match e.kind {
            HirExprKind::Cast(c) => assert_eq!(c.signedness, ScalarSignedness::Unsigned),
            _ => panic!("expected Cast"),
        }
    }
}

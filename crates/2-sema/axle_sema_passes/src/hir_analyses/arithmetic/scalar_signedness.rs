//! Stamp `signedness` on every `HirArithBinary`, `HirCmpBinary`,
//! `HirBitBinary` and `HirCastExpr` from the operand type, so codegen picks
//! the signed or unsigned integer instruction (`sdiv`/`udiv`, `S*`/`U*`
//! predicates, `sext`/`zext`, `sitofp`/`uitofp`) by reading a stamped field
//! rather than hard-coding the signed form — the scalar mirror of the vector
//! path's `HirType::Vec { signed }` ("sema decides, codegen reads",
//! CONV-001).
//!
//! The witness is a pure function of the operand type
//! ([`axle_hir_core::ty::HirType::scalar_signedness`], the single producer):
//! arithmetic and comparison read their `unified_ty`, a cast reads its
//! **source** operand type. The stamp is load-bearing: `u8`…`u64` are
//! ordinary scalars, so a node this pass does not reach keeps the `Signed`
//! default and codegen sign-extends an unsigned value — the miscompile
//! `compile_pass/enums/unsigned_repr_widening.axle` holds.
//!
//! An `enum` operand is the one source whose type does not answer on its
//! own: `E::B as i32` reads a tag stored at the enum's **backing** width,
//! and `HirType::User(id)` says nothing about that width's signedness.
//! The declaration does — `enum E as u8` is checked against `0..=255` at
//! every variant — so the backing type's signedness is collected from the
//! type table here and stamped on the cast. Without it the widening reads
//! every tag as signed, and `E::B = 200` on a `u8` enum arrives as `-56`.
//!
//! Runs in the analyses phase (after every transform that synthesises an
//! arithmetic / comparison / cast node — `const_fold`, `cse`, `licm`,
//! `auto_vectorize`, …), so those nodes are stamped too.

use std::collections::HashMap;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Entry point — stamp every scalar op node in every function body.
pub(crate) fn run(program: &mut HirProgram) {
    // The enums' backing signedness, read before the bodies are borrowed
    // mutably. An enum's tag is stored at its backing width, so a cast off
    // one widens by that type's rule and not by `User(id)`'s default.
    let enum_backing: HashMap<TypeId, ScalarSignedness> = program
        .types
        .iter()
        .filter_map(|(id, def)| {
            let HirTypeDef::Enum { backing, .. } = def else {
                return None;
            };
            Some((*id, backing.scalar_signedness()))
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
    fn source_signedness(&self, ty: &HirType) -> ScalarSignedness {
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
                let signedness = b.unified_ty.scalar_signedness();
                b.set_signedness(signedness);
            }
            HirExprKind::CmpBinary(b) => {
                let signedness = b.unified_ty.scalar_signedness();
                b.set_signedness(signedness);
            }
            HirExprKind::BitBinary(b) => {
                // The **left** operand, not a promoted join: a shift does not
                // promote (`u32 << i64_count` is a `u32`), and for `& | ^` a
                // signedness disagreement is E0037, so the left side answers
                // for both.
                let signedness = b.lhs.ty.scalar_signedness();
                b.set_signedness(signedness);
            }
            HirExprKind::Cast(c) => {
                // The field names *which signed/unsigned instruction*: every
                // cast reads the source's signedness (sext/zext, sitofp/uitofp),
                // except `FloatToInt`, whose source is a float — an inert
                // default — so it reads the target for the fptosi/fptoui choice.
                let signedness = match c.kind == CastKind::FloatToInt {
                    true => c.to.scalar_signedness(),
                    false => self.source_signedness(&c.expr.ty),
                };
                c.set_signedness(signedness);
            }

            // Only these four kinds carry the witness; the exhaustive walk below
            // reaches every child of the rest.
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ops::{ArithOp, BitOp, CastKind, CmpOp};
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::{HirArithBinary, HirBitBinary, HirCastExpr, HirCmpBinary};
    use axle_hir::program::{HirFunction, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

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
                    HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)),
                )),
                rhs: Box::new(expr(
                    ty,
                    HirExprKind::Local(axle_hir_core::ids::LocalId::new(1)),
                )),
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

    /// A cast off an enum reads the enum's declared backing signedness. A `u8`
    /// tag stored as 200 must widen as 200, not as the signed -56 the `User`
    /// type's default would give.
    #[test]
    fn test_stamp_cast_of_unsigned_backed_enum_is_unsigned() {
        let tag = TypeId::new(7);
        let mut e = expr(
            HirType::I32,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(expr(HirType::User(tag), HirExprKind::IntLiteral(200))),
                to: HirType::I32,
                kind: CastKind::IntWidening,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        );
        let mut pass = ScalarSignednessStamper {
            enum_backing: HashMap::from([(tag, ScalarSignedness::Unsigned)]),
        };
        pass.visit_expr(&mut e);
        match e.kind {
            HirExprKind::Cast(c) => assert_eq!(c.signedness, ScalarSignedness::Unsigned),
            _ => panic!("expected Cast"),
        }
    }

    /// Control for the test above: the same cast of a `User` type that declares
    /// no backing keeps the default answer. Without it, a stamper that answered
    /// `Unsigned` for every enum would pass the test above.
    #[test]
    fn test_stamp_cast_of_enum_without_declared_backing_is_signed() {
        let mut e = expr(
            HirType::I32,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(expr(
                    HirType::User(TypeId::new(7)),
                    HirExprKind::IntLiteral(200),
                )),
                to: HirType::I32,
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

    /// The backing type reaches the stamper through `run`, which collects it from
    /// the enum declaration. Without that collection the `u8` tag widens signed.
    #[test]
    fn test_run_cast_of_u8_backed_enum_is_stamped_unsigned() {
        let mut p = HirProgram::new();
        let tag = p.push_type(HirTypeDef::Enum {
            name: "Tag".into(),
            backing: HirType::U8,
            variants: Vec::new(),
            implements: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        });
        let cast = expr(
            HirType::I32,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(expr(HirType::User(tag), HirExprKind::IntLiteral(200))),
                to: HirType::I32,
                kind: CastKind::IntWidening,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        );
        p.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(cast), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        });
        run(&mut p);
        let stamped = match &p.functions[0].body.stmts[0].kind {
            HirStmtKind::Expression(e) => match &e.kind {
                HirExprKind::Cast(c) => c.signedness,
                _ => panic!("expected Cast"),
            },
            _ => panic!("expected an expression statement"),
        };
        assert_eq!(stamped, ScalarSignedness::Unsigned);
    }

    /// A comparison is stamped from its unified operand type: `u32 < u32` is an
    /// unsigned predicate, so `UGT`/`ULT` is chosen, not `SGT`/`SLT`.
    #[test]
    fn test_stamp_cmp_unsigned_scalar_is_unsigned() {
        let mut e = expr(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(expr(HirType::U32, HirExprKind::IntLiteral(1))),
                rhs: Box::new(expr(HirType::U32, HirExprKind::IntLiteral(2))),
                unified_ty: HirType::U32,
                signedness: ScalarSignedness::Signed,
            }),
        );
        stamper().visit_expr(&mut e);
        match e.kind {
            HirExprKind::CmpBinary(b) => assert_eq!(b.signedness, ScalarSignedness::Unsigned),
            _ => panic!("expected CmpBinary"),
        }
    }

    /// The walk reaches the operands of a node: a comparison under an arithmetic
    /// node is stamped from its own operand type. A walk that stopped at the
    /// outer node would leave the inner one at the signed value it was built with.
    #[test]
    fn test_stamp_cmp_nested_under_arith_is_stamped_from_its_operand() {
        let inner = expr(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(expr(HirType::U16, HirExprKind::IntLiteral(1))),
                rhs: Box::new(expr(HirType::U16, HirExprKind::IntLiteral(2))),
                unified_ty: HirType::U16,
                signedness: ScalarSignedness::Signed,
            }),
        );
        let mut e = expr(
            HirType::U64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(inner),
                rhs: i64_lit(1),
                unified_ty: HirType::U64,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        );
        stamper().visit_expr(&mut e);
        let HirExprKind::ArithBinary(arith) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(arith.signedness, ScalarSignedness::Unsigned);
        let HirExprKind::CmpBinary(cmp) = &arith.lhs.kind else {
            panic!("expected the nested CmpBinary");
        };
        assert_eq!(cmp.signedness, ScalarSignedness::Unsigned);
    }

    /// An integer-to-float cast reads its source, so `u32 -> f64` picks the
    /// unsigned conversion and a value above `i32::MAX` stays positive.
    #[test]
    fn test_stamp_int_to_float_reads_the_unsigned_source() {
        const WIDE_U32: i128 = 4_000_000_000;
        let mut e = expr(
            HirType::F64,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(expr(HirType::U32, HirExprKind::IntLiteral(WIDE_U32))),
                to: HirType::F64,
                kind: CastKind::IntToFloat,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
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

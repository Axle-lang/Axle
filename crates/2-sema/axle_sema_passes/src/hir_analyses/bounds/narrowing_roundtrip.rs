//! `x as i32 as i64` under a proven fit becomes `x`.
//!
//! A bounded accessor takes an `i32` index, and the retarget `fault_lower` and
//! the ordinary lowering perform leaves the caller's `x as i32` under the
//! accessor body's own `as i64`. Once `range` or `relational` stamped the
//! truncation `NarrowingFit::SignedValue`, the pair is the identity on `x`, and
//! this walk writes it that way. LLVM cannot do it from the `nsw` flag: it
//! rewrites `sext (trunc nsw x)` into a shift pair that has dropped the flag,
//! so left in the tree the pair costs two ALU operations on every address built
//! through it, at every optimisation level.
//!
//! **Entry**: `relational` has stamped the width witness, and `fault_lower` and
//! `accessor_coalesce` have finished moving casts about — the recognisers they
//! run read the pair, so folding earlier would blind them. **Exit**: no
//! sign-extension of a proven truncation of its own type remains; every other
//! node is untouched.
//!
//! **Which way "conservative" runs.** A missed fold keeps the pair and costs the
//! two operations. A *wrong* fold changes the value an index carries, so the
//! walk acts only on the witness a pass wrote (`HirExpr::take_proven_round_trip`
//! reads the stamp and nothing else), never on the shape of the pair.

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_decisions::{record, Decision, Outcome, Subject};

/// The name this pass files its journal entries under.
pub(crate) const PASS_NAME: &str = "narrowing_roundtrip";

/// Entry point: fold every proven round trip in the program's rewritable bodies.
pub(crate) fn run(program: &mut HirProgram) {
    for function in program.iter_rewritable_functions_mut() {
        RoundTripFolder.visit_block(&mut function.body);
    }
}

struct RoundTripFolder;

impl HirVisitMut for RoundTripFolder {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Children first: a folded operand may itself be the outer half of
        // another pair.
        walk_hir_expr_mut(self, expr);
        let id = expr.id;
        let Some(folded) = expr.take_proven_round_trip() else {
            return;
        };
        let proven_by = folded.proven_by;
        record(move || Decision {
            pass: PASS_NAME,
            function: None,
            node: Some(id),
            subject: Subject::NarrowingWidth,
            outcome: Outcome::Applied(proven_by),
            detail: "sign-extension of a value-preserving truncation read back as its operand"
                .to_string(),
        });
        *expr = folded.operand;
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::{ArithOp, CastKind};
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::NarrowingFit;

    use axle_hir::expr::{HirArithBinary, HirCastExpr, HirExprKind};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    const OPERAND_ID: u32 = 7;
    const INNER_ID: u32 = 8;
    const OUTER_ID: u32 = 9;
    const ARITH_ID: u32 = 10;
    const LITERAL_ID: u32 = 11;

    /// `x : ty`, the local a round trip reads back.
    fn operand(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(OPERAND_ID),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    /// A cast node carrying `fit` as its narrowing witness.
    fn cast(
        id: u32,
        to: HirType,
        kind: CastKind,
        fit: NarrowingFit,
        signedness: ScalarSignedness,
        source: HirExpr,
    ) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(source),
                to,
                kind,
                narrowing_fit: Stamped::new(fit, PassId::Relational, Reason::ContainerWidthBound),
                signedness,
            }),
        )
    }

    /// `((x : i64) as i32) as i64`: the pair an `i32` accessor index leaves
    /// behind, with the witness and the widening's signedness as parameters.
    fn round_trip(fit: NarrowingFit, widening: ScalarSignedness) -> HirExpr {
        let truncation = cast(
            INNER_ID,
            HirType::I32,
            CastKind::IntTruncation,
            fit,
            ScalarSignedness::Signed,
            operand(HirType::I64),
        );
        cast(
            OUTER_ID,
            HirType::I64,
            CastKind::IntWidening,
            NarrowingFit::Unknown,
            widening,
            truncation,
        )
    }

    /// A one-function program whose body is the single expression `expr`.
    fn program_evaluating(expr: HirExpr) -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(expr), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        });
        program
    }

    /// The expression the single statement of the first function evaluates.
    fn evaluated(program: &HirProgram) -> &HirExpr {
        let HirStmtKind::Expression(expr) = &program.functions[0].body.stmts[0].kind else {
            panic!("the fixture body is one expression statement");
        };
        expr
    }

    #[test]
    fn test_narrowing_roundtrip_proven_signed_pair_folds_to_its_operand() {
        let mut program = program_evaluating(round_trip(
            NarrowingFit::SignedValue,
            ScalarSignedness::Signed,
        ));
        run(&mut program);
        let folded = evaluated(&program);
        assert!(
            matches!(folded.kind, HirExprKind::Local(_)),
            "a proven signed round trip is the identity on its operand"
        );
        assert_eq!(
            folded.id,
            HirNodeId::new(OPERAND_ID),
            "the folded node keeps the operand's own id"
        );
    }

    #[test]
    fn test_narrowing_roundtrip_unproven_truncation_pair_is_kept() {
        let mut program =
            program_evaluating(round_trip(NarrowingFit::Unknown, ScalarSignedness::Signed));
        run(&mut program);
        assert_eq!(
            evaluated(&program).id,
            HirNodeId::new(OUTER_ID),
            "a truncation no pass proved keeps its widening node"
        );
    }

    #[test]
    fn test_narrowing_roundtrip_zero_extension_of_a_proven_truncation_is_kept() {
        let mut program = program_evaluating(round_trip(
            NarrowingFit::SignedValue,
            ScalarSignedness::Unsigned,
        ));
        run(&mut program);
        assert_eq!(
            evaluated(&program).id,
            HirNodeId::new(OUTER_ID),
            "`zext (trunc x)` is not the identity on `x`, whatever the witness says"
        );
    }

    #[test]
    fn test_narrowing_roundtrip_lone_proven_truncation_is_kept() {
        let mut program = program_evaluating(cast(
            INNER_ID,
            HirType::I32,
            CastKind::IntTruncation,
            NarrowingFit::SignedValue,
            ScalarSignedness::Signed,
            operand(HirType::I64),
        ));
        run(&mut program);
        assert_eq!(
            evaluated(&program).id,
            HirNodeId::new(INNER_ID),
            "without the widening there is no identity to read back"
        );
    }

    #[test]
    fn test_narrowing_roundtrip_pair_over_an_operand_of_another_width_is_kept() {
        // `i16 -> i8 -> i64` truncates the `i16` before widening it again, so
        // the pair is not the identity on the `i16` even under a proof.
        let truncation = cast(
            INNER_ID,
            HirType::I8,
            CastKind::IntTruncation,
            NarrowingFit::SignedValue,
            ScalarSignedness::Signed,
            operand(HirType::I16),
        );
        let pair = cast(
            OUTER_ID,
            HirType::I64,
            CastKind::IntWidening,
            NarrowingFit::Unknown,
            ScalarSignedness::Signed,
            truncation,
        );
        let mut program = program_evaluating(pair);
        run(&mut program);
        assert_eq!(evaluated(&program).id, HirNodeId::new(OUTER_ID));
    }

    #[test]
    fn test_narrowing_roundtrip_proven_pair_inside_arithmetic_folds_in_place() {
        // The walk folds children first, so a pair that is an operand of a sum
        // is reached and replaced where it sits, not only at a statement root.
        let literal = HirExpr::new(
            HirNodeId::new(LITERAL_ID),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(1),
        );
        let sum = HirExpr::new(
            HirNodeId::new(ARITH_ID),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(round_trip(
                    NarrowingFit::SignedValue,
                    ScalarSignedness::Signed,
                )),
                rhs: Box::new(literal),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        );
        let mut program = program_evaluating(sum);
        run(&mut program);
        let HirExprKind::ArithBinary(bin) = &evaluated(&program).kind else {
            panic!("the statement is still the sum");
        };
        assert!(
            matches!(bin.lhs.kind, HirExprKind::Local(_)),
            "the proven pair under the sum is folded to its operand"
        );
    }
}

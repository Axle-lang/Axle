//! `match type <T> { Pattern => body, … }` — compile-time type switch.
//!
//! Sema owns this construct end to end; it never reaches codegen
//! (CONV-001). Two outcomes:
//!
//! * **Concrete scrutinee** (no `TypeParam`) — the matching arm is
//!   selected here and the whole expression folds to that arm's body,
//!   so no `MatchType` HIR node survives.
//! * **Abstract scrutinee** (carries a `TypeParam`, i.e. a generic
//!   template body) — a [`HirExprKind::MatchType`] node is emitted and
//!   carried to instantiation, where `BodySubstituter` substitutes the
//!   scrutinee and folds it to the chosen arm.

use axle_ast::{MatchTypeArm, MatchTypeBody, TypePattern};
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirMatchType, HirMatchTypeArm, HirMatchTypePattern, HirType};

use super::convert_expression;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::stdlib_class::contains_type_param;
use crate::hir_builder::types::resolve_type;

pub(crate) fn check(
    ctx: &mut LowerCtx,
    scrutinee: &axle_ast::AxleType,
    arms: &[MatchTypeArm],
    span: Span,
) -> HirExpr {
    let scrut_ty = resolve_type(ctx, scrutinee, span);
    let hir_arms: Vec<HirMatchTypeArm> = arms
        .iter()
        .map(|arm| HirMatchTypeArm {
            pattern: lower_pattern(ctx, &arm.pattern, arm.span),
            body: lower_body(ctx, &arm.body, arm.span),
            unsupported: match &arm.body {
                MatchTypeBody::Unsupported(msg) => Some(msg.clone()),
                MatchTypeBody::Expr(_) => None,
            },
        })
        .collect();

    // A concrete scrutinee is decided now: fold to the chosen arm so no node
    // reaches codegen. An abstract one (template body) is deferred, and the node
    // stands in with the type of the first arm that has one — an `unsupported`
    // arm's body is an `Error` placeholder, and a placeholder read as the node's
    // type would absorb every check the template body runs (`let s : string =
    // match type …` with an `unsupported` first arm would pass with `i32` arms).
    if contains_type_param(&scrut_ty) {
        let ty = hir_arms
            .iter()
            .find(|a| a.unsupported.is_none())
            .map(|a| a.body.ty.clone())
            .unwrap_or(HirType::Unit);
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::MatchType(HirMatchType {
                scrutinee_ty: scrut_ty,
                arms: hir_arms,
            }),
        );
    }
    fold_concrete(ctx, &scrut_ty, hir_arms, span)
}

/// Select the arm a concrete scrutinee resolves to: the first `Exact`
/// whose type equals the scrutinee, else the first `Wildcard`. With no
/// match the type switch is non-exhaustive — a hard error.
fn fold_concrete(
    ctx: &mut LowerCtx,
    scrut_ty: &HirType,
    arms: Vec<HirMatchTypeArm>,
    span: Span,
) -> HirExpr {
    let chosen = arms
        .iter()
        .position(|a| pattern_matches(&a.pattern, scrut_ty))
        .or_else(|| {
            arms.iter()
                .position(|a| matches!(a.pattern, HirMatchTypePattern::Wildcard))
        });
    match chosen {
        Some(i) => {
            let arm = arms.into_iter().nth(i).unwrap_or_else(|| HirMatchTypeArm {
                pattern: HirMatchTypePattern::Wildcard,
                body: ctx.make_error(span, HirType::Error),
                unsupported: None,
            });
            // Selecting an `unsupported "msg"` arm is a deliberate
            // compile-time rejection — raise it here so the `Error`
            // placeholder never travels to codegen (CONV-001).
            if let Some(msg) = arm.unsupported {
                ctx.err(SemanticError::match_type_unsupported(&msg, span));
                return ctx.make_error(span, HirType::Error);
            }
            arm.body
        }
        None => {
            let pretty = ctx.pretty_type(scrut_ty);
            ctx.err(SemanticError::match_not_exhaustive(&pretty, span));
            ctx.make_error(span, HirType::Error)
        }
    }
}

/// Lower a [`TypePattern`] to its HIR form. `WildcardWhere` (a bound-guarded
/// blanket) collapses to a plain `Wildcard` here — its bound check is a
/// deferred milestone; the catch-all behaviour is honoured meanwhile.
fn lower_pattern(ctx: &mut LowerCtx, pat: &TypePattern, span: Span) -> HirMatchTypePattern {
    match pat {
        TypePattern::Type(t) => HirMatchTypePattern::Exact(resolve_type(ctx, t, span)),
        TypePattern::AnyOf(types) => {
            HirMatchTypePattern::AnyOf(types.iter().map(|t| resolve_type(ctx, t, span)).collect())
        }
        TypePattern::Wildcard | TypePattern::WildcardWhere(_) => HirMatchTypePattern::Wildcard,
    }
}

/// Does a concrete `scrut_ty` match this arm pattern? An `Exact` matches
/// on equality, an `AnyOf` on membership; `Wildcard` is handled by the
/// caller's fallback so it is not a match here.
fn pattern_matches(pat: &HirMatchTypePattern, scrut_ty: &HirType) -> bool {
    match pat {
        HirMatchTypePattern::Exact(t) => t == scrut_ty,
        HirMatchTypePattern::AnyOf(types) => types.iter().any(|t| t == scrut_ty),
        HirMatchTypePattern::Wildcard => false,
    }
}

/// Lower an arm body. `unsupported "msg"` lowers to an `Error` placeholder:
/// selecting it is a compile-time failure, surfaced when the arm is folded.
fn lower_body(ctx: &mut LowerCtx, body: &MatchTypeBody, span: Span) -> HirExpr {
    match body {
        MatchTypeBody::Expr(e) => convert_expression(ctx, e),
        MatchTypeBody::Unsupported(_) => ctx.make_error(span, HirType::Error),
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::{AxleType, Expression, ExpressionKind, NodeId};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn test_contains_type_param_bare_is_true() {
        assert!(contains_type_param(&HirType::TypeParam(0)));
    }

    #[test]
    fn test_contains_type_param_nested_is_true() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::TypeParam(
            1,
        )))));
        assert!(contains_type_param(&ty));
    }

    #[test]
    fn test_contains_type_param_concrete_is_false() {
        assert!(!contains_type_param(&HirType::I32));
        assert!(!contains_type_param(&HirType::Nullable(Box::new(
            HirType::String
        ))));
    }

    /// A concrete `match type i32 { i32 => 1, _ => 0 }` folds to the
    /// exact arm — no `MatchType` node survives.
    #[test]
    fn test_check_concrete_folds_to_exact_arm() {
        let mut ctx = LowerCtx::new();
        let arms = vec![
            MatchTypeArm {
                pattern: TypePattern::Type(AxleType::I32),
                body: MatchTypeBody::Expr(Box::new(Expression::new(
                    ExpressionKind::IntLiteral(1),
                    sp(),
                    NodeId::new(0),
                ))),
                span: sp(),
            },
            MatchTypeArm {
                pattern: TypePattern::Wildcard,
                body: MatchTypeBody::Expr(Box::new(Expression::new(
                    ExpressionKind::IntLiteral(0),
                    sp(),
                    NodeId::new(0),
                ))),
                span: sp(),
            },
        ];
        let e = check(&mut ctx, &AxleType::I32, &arms, sp());
        assert!(matches!(e.kind, HirExprKind::IntLiteral(1)));
    }

    /// An abstract scrutinee whose first arm is `unsupported` takes its
    /// node type from the first arm with a real body, not from the
    /// `Error` placeholder — so the template body's own checks on the
    /// value still see `i32`.
    #[test]
    fn test_check_abstract_node_type_skips_unsupported_first_arm() {
        let mut ctx = LowerCtx::new();
        ctx.type_param_scope.push("T".into());
        let arms = vec![
            MatchTypeArm {
                pattern: TypePattern::Type(AxleType::F64),
                body: MatchTypeBody::Unsupported("no float here".into()),
                span: sp(),
            },
            MatchTypeArm {
                pattern: TypePattern::Type(AxleType::I32),
                body: MatchTypeBody::Expr(Box::new(Expression::new(
                    ExpressionKind::IntLiteral(1),
                    sp(),
                    NodeId::new(0),
                ))),
                span: sp(),
            },
        ];
        let scrutinee = AxleType::Named {
            name: "T".into(),
            generic_args: Vec::new(),
            is_dyn: false,
        };
        let e = check(&mut ctx, &scrutinee, &arms, sp());
        assert!(matches!(e.kind, HirExprKind::MatchType(_)));
        assert_eq!(e.ty, HirType::I32);
    }

    /// A concrete scrutinee with no matching arm and no wildcard is a
    /// non-exhaustive error.
    #[test]
    fn test_check_concrete_no_match_errors() {
        let mut ctx = LowerCtx::new();
        let arms = vec![MatchTypeArm {
            pattern: TypePattern::Type(AxleType::Boolean),
            body: MatchTypeBody::Expr(Box::new(Expression::new(
                ExpressionKind::IntLiteral(1),
                sp(),
                NodeId::new(0),
            ))),
            span: sp(),
        }];
        let e = check(&mut ctx, &AxleType::I32, &arms, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.take_errors().len(), 1);
    }
}

/// Source-level `match type` cases: selection order, alternation, the
/// `unsupported` arm, and the refusal of a switch no arm covers. Each folds
/// through the whole front end, so the value a test reads is the arm sema chose.
#[cfg(test)]
mod source_match_type_tests {
    use axle_hir::{HirExprKind, HirStmtKind};

    use crate::error::ErrorCode;
    use crate::tests::{analyze_code, user_fn};

    /// The arm selected by a `match type` over `i32` is the one whose literal
    /// the folded `return` holds.
    const WILDCARD_ONLY_ARM: i128 = 5;
    const EXACT_ARM: i128 = 1;
    const ALTERNATION_ARM: i128 = 2;

    /// The integer literal `main` returns once `match type` has folded.
    fn returned_literal(source: &str) -> i128 {
        let hir = analyze_code(source).expect("the fixture must be accepted");
        let main = user_fn(&hir, "main");
        main.body
            .stmts
            .iter()
            .find_map(|stmt| match &stmt.kind {
                HirStmtKind::Return(Some(value)) => match &value.kind {
                    HirExprKind::IntLiteral(v) => Some(*v),
                    _ => None,
                },
                _ => None,
            })
            .expect("main returns an integer literal")
    }

    fn assert_refused_with(source: &str, code: ErrorCode) {
        let errs = analyze_code(source).expect_err("the fixture must be refused");
        assert!(
            errs.iter().any(|e| e.code == code),
            "expected {code:?} among {errs:?}"
        );
    }

    #[test]
    fn test_match_type_over_a_missing_case_is_refused() {
        assert_refused_with(
            "fn main() : i32 { return match type string { i32 => 1, i64 => 2 }; }",
            ErrorCode::E0001,
        );
    }

    #[test]
    fn test_match_type_wildcard_only_selects_the_wildcard_arm() {
        assert_eq!(
            returned_literal("fn main() : i32 { return match type string { _ => 5 }; }"),
            WILDCARD_ONLY_ARM
        );
    }

    /// An exact arm wins over a wildcard written before it. Selection is by
    /// type, not by position, so the earlier `_` does not shadow `i32`.
    #[test]
    fn test_match_type_exact_arm_beats_an_earlier_wildcard() {
        assert_eq!(
            returned_literal("fn main() : i32 { return match type i32 { _ => 0, i32 => 1 }; }"),
            EXACT_ARM
        );
    }

    #[test]
    fn test_match_type_alternation_selects_a_listed_member() {
        assert_eq!(
            returned_literal(
                "fn main() : i32 { return match type i64 { i32 | i64 => 2, _ => 0 }; }"
            ),
            ALTERNATION_ARM
        );
    }

    /// An `unsupported` arm that is not the selected one is not an error: the
    /// refusal is raised only when that arm is chosen.
    #[test]
    fn test_match_type_unsupported_arm_not_selected_is_accepted() {
        assert_eq!(
            returned_literal(
                r#"fn main() : i32 { return match type i64 { i32 => unsupported "no", i64 => 2, _ => 0 }; }"#
            ),
            ALTERNATION_ARM
        );
    }

    #[test]
    fn test_match_type_unsupported_wildcard_arm_selected_is_refused() {
        assert_refused_with(
            r#"fn main() : i32 { return match type string { i32 => 1, _ => unsupported "string" }; }"#,
            ErrorCode::E0602,
        );
    }

    /// The arms that are not selected are still resolved, so a name that does
    /// not exist is refused even in an arm the switch never takes.
    #[test]
    fn test_match_type_unselected_arm_still_resolves_its_names() {
        assert_refused_with(
            "fn main() : i32 { return match type i32 { i32 => 1, _ => missingName }; }",
            ErrorCode::E0002,
        );
    }

    #[test]
    fn test_match_type_alternation_without_a_covering_arm_is_refused() {
        assert_refused_with(
            "fn main() : i32 { return match type bool { i32 | i64 => 1 }; }",
            ErrorCode::E0001,
        );
    }
}

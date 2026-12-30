//! Unit tests for the expression dispatcher.
//!
//! Each test exercises one `HirExprKind` outcome of
//! `convert_expression` — matching, peeling, error recovery.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ops::{ArithOp, BitOp, CmpOp, LogicOp};

use axle_ast::declaration::Mutability;
use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::expression::Expression;
use axle_ast::NodeId;
use axle_hir::expr::{
    HirArithBinary, HirBitBinary, HirCmpBinary, HirExprKind, HirLogicBinary, HirRangeBinary,
};

use super::*;

fn sp() -> Span {
    Span::new(0, 1)
}

fn int_ast(v: i128) -> Expression {
    Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
}

fn bool_ast(b: bool) -> Expression {
    Expression::new(ExpressionKind::BoolLiteral(b), sp(), NodeId::new(0))
}

#[test]
fn add_two_ints_produces_arith_binary() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(int_ast(1)),
            op: AstBinaryOp::Add,
            right: Box::new(int_ast(2)),
        },
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert_eq!(hir.ty, HirType::I32);
    assert!(matches!(
        hir.kind,
        HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            ..
        })
    ));
}

#[test]
fn less_than_produces_cmp_binary_of_bool() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(int_ast(1)),
            op: AstBinaryOp::Less,
            right: Box::new(int_ast(2)),
        },
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert_eq!(hir.ty, HirType::Bool);
    assert!(matches!(
        hir.kind,
        HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Less,
            ..
        })
    ));
}

#[test]
fn and_produces_logic_binary() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(bool_ast(true)),
            op: AstBinaryOp::And,
            right: Box::new(bool_ast(false)),
        },
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert_eq!(hir.ty, HirType::Bool);
    assert!(matches!(
        hir.kind,
        HirExprKind::LogicBinary(HirLogicBinary {
            op: LogicOp::And,
            ..
        })
    ));
}

#[test]
fn bit_or_produces_bit_binary() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(int_ast(0xff)),
            op: AstBinaryOp::BitOr,
            right: Box::new(int_ast(0x0f)),
        },
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert_eq!(hir.ty, HirType::I32);
    assert!(matches!(
        hir.kind,
        HirExprKind::BitBinary(HirBitBinary { op: BitOp::Or, .. })
    ));
}

#[test]
fn exclusive_range_produces_range_binary() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(int_ast(0)),
            op: AstBinaryOp::Range,
            right: Box::new(int_ast(10)),
        },
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert_eq!(hir.ty, HirType::Range(Box::new(HirType::I32)));
    assert!(matches!(
        hir.kind,
        HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            ..
        })
    ));
}

fn str_ast(s: &str) -> Expression {
    Expression::new(
        ExpressionKind::StringLiteral(s.to_string()),
        sp(),
        NodeId::new(0),
    )
}

#[test]
fn add_two_string_literals_folds_to_one_literal() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(str_ast("a")),
            op: AstBinaryOp::Add,
            right: Box::new(str_ast("b")),
        },
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert_eq!(hir.ty, HirType::String);
    let HirExprKind::StringLiteral(id) = hir.kind else {
        panic!("expected a folded StringLiteral, got {:?}", hir.kind);
    };
    assert_eq!(ctx.program.string(id), "ab");
}

#[test]
fn add_string_and_int_literal_folds_to_decimal_text() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(str_ast("x")),
            op: AstBinaryOp::Add,
            right: Box::new(int_ast(1)),
        },
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert_eq!(hir.ty, HirType::String);
    let HirExprKind::StringLiteral(id) = hir.kind else {
        panic!("expected a folded StringLiteral, got {:?}", hir.kind);
    };
    assert_eq!(ctx.program.string(id), "x1");
}

#[test]
fn add_two_ints_is_not_string_concat() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(
        ExpressionKind::Binary {
            left: Box::new(int_ast(1)),
            op: AstBinaryOp::Add,
            right: Box::new(int_ast(2)),
        },
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert!(matches!(hir.kind, HirExprKind::ArithBinary { .. }));
}

#[test]
fn identifier_hits_scope_as_local() {
    use axle_hir_core::ids::LocalId;

    use crate::hir_builder::scope::{Symbol, SymbolKind};

    let mut ctx = LowerCtx::new();
    ctx.fn_ctx.scope.declare(
        "x".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(2)),
            ty: HirType::I32,
            mutability: Mutability::Mutable,
        },
    );
    let e = Expression::new(ExpressionKind::Identifier("x".into()), sp(), NodeId::new(0));
    let hir = convert_expression(&mut ctx, &e);
    assert_eq!(hir.ty, HirType::I32);
    assert!(matches!(hir.kind, HirExprKind::Local(id) if id == LocalId::new(2)));
}

#[test]
fn identifier_miss_emits_error_and_placeholder() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(
        ExpressionKind::Identifier("ghost".into()),
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert!(matches!(hir.kind, HirExprKind::Error));
    assert_eq!(ctx.take_errors().len(), 1);
}

#[test]
fn self_routes_to_self_variant() {
    let mut ctx = LowerCtx::new();
    let e = Expression::new(ExpressionKind::SelfExpr, sp(), NodeId::new(0));
    let hir = convert_expression(&mut ctx, &e);
    assert!(matches!(hir.kind, HirExprKind::SelfExpr));
}

#[test]
fn scoped_path_routes_to_scoped_path_variant() {
    let mut ctx = LowerCtx::new();
    // The namespace must be registered, else `scoped_path::check`
    // returns `HirExpr::Error` rather than a sentinel id.
    ctx.naming.ids.insert_type("Color".into(), TypeId::new(0));
    let ns = Expression::new(
        ExpressionKind::Identifier("Color".into()),
        sp(),
        NodeId::new(0),
    );
    let e = Expression::new(
        ExpressionKind::ScopedPath {
            namespace: Box::new(ns),
            name: "Red".into(),
            generic_args: Vec::new(),
        },
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    let HirExprKind::ScopedPath { name, .. } = hir.kind else {
        panic!("expected ScopedPath");
    };
    assert_eq!(name, "Red");
}

#[test]
fn null_coalesce_peels_nullable() {
    // `Nullable<i32> ?? i32` must peel one wrapper and produce a
    // `NullCoalesce` node typed `i32`.
    let mut ctx = LowerCtx::new();
    let lhs = ctx.make_expr(
        sp(),
        HirType::Nullable(Box::new(HirType::I32)),
        HirExprKind::NullLiteral,
    );
    let rhs = ctx.make_expr(sp(), HirType::I32, HirExprKind::IntLiteral(0));
    let hir = check_null_coalesce(&mut ctx, lhs, rhs, sp());
    assert_eq!(hir.ty, HirType::I32);
    assert!(matches!(hir.kind, HirExprKind::NullCoalesce(_)));
    assert!(ctx.take_errors().is_empty());
}

#[test]
fn null_coalesce_on_non_nullable_lhs_emits_diagnostic() {
    // A plain non-pointer-like `lhs` (`i32`) cannot be null-coalesced —
    // surfacing a typed diagnostic and an `Error` placeholder.
    let mut ctx = LowerCtx::new();
    let lhs = ctx.make_expr(sp(), HirType::I32, HirExprKind::IntLiteral(1));
    let rhs = ctx.make_expr(sp(), HirType::I32, HirExprKind::IntLiteral(0));
    let hir = check_null_coalesce(&mut ctx, lhs, rhs, sp());
    assert!(matches!(hir.kind, HirExprKind::Error));
    assert_eq!(
        ctx.take_errors().len(),
        1,
        "a non-nullable lhs must emit exactly one diagnostic"
    );
}

#[test]
fn interpolation_lowers_to_string_concat() {
    use axle_ast::expression::StringPart;
    let mut ctx = LowerCtx::new();
    let parts = vec![
        StringPart::Literal("hello ".to_string()),
        StringPart::Expression(Box::new(int_ast(42))),
    ];
    let e = Expression::new(
        ExpressionKind::StringInterpolation(parts),
        sp(),
        NodeId::new(0),
    );
    let hir = convert_expression(&mut ctx, &e);
    assert_eq!(hir.ty, HirType::String);
    let HirExprKind::StringLiteral(id) = hir.kind else {
        panic!("expected a folded StringLiteral, got {:?}", hir.kind);
    };
    assert_eq!(ctx.program.string(id), "hello 42");
}

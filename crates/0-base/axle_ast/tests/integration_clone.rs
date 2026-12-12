use axle_ast::declaration::*;
use axle_ast::expression::*;
use axle_ast::statement::*;
use axle_ast::types::*;
use axle_ast::{NodeId, Span};

// ============ CLONING AND COMPARISON ============

#[test]
fn test_clone_expression() {
    let expr = Expression::new(
        ExpressionKind::IntLiteral(42),
        Span::new(0, 2),
        NodeId::new(0),
    );
    let cloned = expr.clone();

    assert_eq!(expr.span, cloned.span);
    assert!(matches!(cloned.kind, ExpressionKind::IntLiteral(42)));
}

#[test]
fn test_clone_statement() {
    let stmt = Statement::new(StatementKind::Break, Span::new(0, 5), NodeId::new(0));
    let cloned = stmt.clone();

    assert_eq!(stmt.span, cloned.span);
    assert!(matches!(cloned.kind, StatementKind::Break));
}

#[test]
fn test_clone_declaration() {
    let var = VariableDecl {
        name: "x".to_string(),
        var_type: Some(AxleType::I32),
        mutability: Mutability::Mutable,
        initializer: None,
        span: Span::dummy(),
    };

    let decl = Declaration::new(
        DeclarationKind::Variable(var),
        Span::new(0, 5),
        NodeId::new(0),
    );
    let cloned = decl.clone();

    assert_eq!(decl.span, cloned.span);
}

#[test]
fn test_type_equality() {
    let type1 = AxleType::I32;
    let type2 = AxleType::I32;

    assert_eq!(type1, type2);
}

#[test]
fn test_mutability_variants() {
    let mutable_mut = Mutability::Mutable;
    let const_mut = Mutability::Immutable;

    assert_eq!(mutable_mut, Mutability::Mutable);
    assert_eq!(const_mut, Mutability::Immutable);
    assert_ne!(mutable_mut, const_mut);
}

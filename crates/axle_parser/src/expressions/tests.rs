//! Integration tests for expression parsing.

#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use crate::parser::Parser;
    use axle_ast::{Expression, ExpressionKind};
    use axle_lexer::tokenize;

    fn parse_expr_ok(source: &str) -> Expression {
        let tokens = tokenize(source).expect("Lexer failed");
        let mut parser = Parser::new(tokens);
        parser.parse_expression().expect("Parse failed")
    }

    #[test]
    fn test_integer_literal() {
        let expr = parse_expr_ok("42");
        assert!(matches!(expr.kind, ExpressionKind::IntLiteral(42)));
    }

    #[test]
    fn test_binary_add() {
        let expr = parse_expr_ok("1 + 2");
        assert!(matches!(expr.kind, ExpressionKind::Binary { .. }));
    }

    #[test]
    fn test_ternary() {
        let expr = parse_expr_ok("a > b ? 1 : 2");
        assert!(matches!(expr.kind, ExpressionKind::Ternary { .. }));
    }

    #[test]
    fn test_function_call() {
        let expr = parse_expr_ok("foo(1, 2)");
        assert!(matches!(expr.kind, ExpressionKind::FunctionCall { .. }));
    }

    #[test]
    fn test_field_access() {
        let expr = parse_expr_ok("x.y");
        assert!(matches!(expr.kind, ExpressionKind::FieldAccess { .. }));
    }

    #[test]
    fn test_tuple_access_numeric_selector() {
        // `x.0` is a tuple element access, not a named field.
        let expr = parse_expr_ok("x.0");
        assert!(matches!(
            expr.kind,
            ExpressionKind::TupleAccess { index: 0, .. }
        ));
        let expr = parse_expr_ok("pair.1");
        assert!(matches!(
            expr.kind,
            ExpressionKind::TupleAccess { index: 1, .. }
        ));
    }

    #[test]
    fn test_tuple_access_chains_with_field() {
        // `a.0.b` — tuple element then a named field on the result.
        let expr = parse_expr_ok("a.0.b");
        let ExpressionKind::FieldAccess { object, field } = expr.kind else {
            panic!("expected outer FieldAccess, got {:?}", expr.kind);
        };
        assert_eq!(field, "b");
        assert!(matches!(
            object.kind,
            ExpressionKind::TupleAccess { index: 0, .. }
        ));
    }

    #[test]
    fn test_method_call() {
        let expr = parse_expr_ok("x.foo(42)");
        assert!(matches!(expr.kind, ExpressionKind::MethodCall { .. }));
    }

    #[test]
    fn test_array_init() {
        let expr = parse_expr_ok("[1, 2, 3]");
        assert!(matches!(expr.kind, ExpressionKind::ArrayInit(_)));
    }

    #[test]
    fn typed_array_constructor_zero_init() {
        // `T[N]` with no fill expression — parser synthesises the
        // language default and routes to `ArrayRepeat`.
        let expr = parse_expr_ok("boolean[81000]");
        let ExpressionKind::ArrayRepeat { value, count } = &expr.kind else {
            panic!("expected ArrayRepeat, got {:?}", expr.kind);
        };
        assert!(matches!(value.kind, ExpressionKind::BoolLiteral(false)));
        assert!(matches!(count.kind, ExpressionKind::IntLiteral(81000)));
    }

    #[test]
    fn typed_array_constructor_explicit_fill() {
        // `T[N](v)` parses the override fill argument.
        let expr = parse_expr_ok("i32[100](-1)");
        let ExpressionKind::ArrayRepeat { value, count } = &expr.kind else {
            panic!("expected ArrayRepeat");
        };
        // -1 lowers as Unary(Negate, IntLiteral(1)) at the AST level.
        assert!(matches!(value.kind, ExpressionKind::Unary { .. }));
        assert!(matches!(count.kind, ExpressionKind::IntLiteral(100)));
    }

    #[test]
    fn typed_array_constructor_distinguishes_from_index() {
        // `arr[5]` is still indexing, not the typed constructor — only
        // type-keyword tokens flip into constructor parsing.
        let expr = parse_expr_ok("arr[5]");
        assert!(matches!(expr.kind, ExpressionKind::IndexAccess { .. }));
    }
}

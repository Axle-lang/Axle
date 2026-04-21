//! Integration tests for expression parsing.

#[cfg(test)]
mod tests {
    use crate::parser::Parser;
    use axle_ast::{tokenize, Expression, ExpressionKind};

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
    fn test_method_call() {
        let expr = parse_expr_ok("x.foo(42)");
        assert!(matches!(expr.kind, ExpressionKind::MethodCall { .. }));
    }

    #[test]
    fn test_array_init() {
        let expr = parse_expr_ok("[1, 2, 3]");
        assert!(matches!(expr.kind, ExpressionKind::ArrayInit(_)));
    }
}

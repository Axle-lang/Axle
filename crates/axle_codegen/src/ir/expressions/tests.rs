//! Unit tests for codegen_expression.
#[cfg(test)]
mod tests {
    use crate::codegen::Codegen;
    use axle_ast::types::AxleType;
    use axle_ast::{Expression, ExpressionKind, NodeId};
    use axle_common::Span;
    use inkwell::context::Context;
    /// Test that integer literals can be evaluated.
    #[test]
    fn test_codegen_integer_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        let expr =
            Expression::with_type(ExpressionKind::IntLiteral(42), Span::dummy(), AxleType::I32, NodeId::new(0));
        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }
    /// Test that float literals can be evaluated.
    #[test]
    fn test_codegen_float_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        let expr = Expression::with_type(
            ExpressionKind::FloatLiteral(3.14),
            Span::dummy(),
            AxleType::F64,
        NodeId::new(0),
        );
        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }
    /// Test that boolean literals can be evaluated.
    #[test]
    fn test_codegen_bool_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        let expr = Expression::with_type(
            ExpressionKind::BoolLiteral(true),
            Span::dummy(),
            AxleType::Boolean,
            NodeId::new(0),
        );
        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }
}

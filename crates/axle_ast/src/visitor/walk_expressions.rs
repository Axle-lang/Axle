use crate::expression::{Expression, ExpressionKind, LambdaBody, StringPart};
use crate::types::AxleType;

use super::{walk_block, AstVisitor};

pub fn walk_expression(visitor: &mut dyn AstVisitor, expr: &Expression) {
    visitor.visit_expression(expr);
    match &expr.kind {
        ExpressionKind::Binary { left, right, .. } => {
            walk_expression(visitor, left);
            walk_expression(visitor, right);
        }
        ExpressionKind::Unary { operand, .. } => {
            walk_expression(visitor, operand);
        }
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. }
        | ExpressionKind::TupleAccess { object, .. } => {
            walk_expression(visitor, object);
        }
        ExpressionKind::IndexAccess { object, index } => {
            walk_expression(visitor, object);
            walk_expression(visitor, index);
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            walk_expression(visitor, callee);
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            walk_expression(visitor, object);
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        ExpressionKind::Malloc { target_type, count } => {
            walk_type(visitor, target_type);
            walk_expression(visitor, count);
        }
        ExpressionKind::New { args, .. } => {
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        ExpressionKind::Spawn(expr) => {
            walk_expression(visitor, expr);
        }
        ExpressionKind::StructInit { fields, .. } => {
            for field in fields {
                walk_expression(visitor, &field.value);
            }
        }
        ExpressionKind::ArrayInit(exprs) => {
            for expr in exprs {
                walk_expression(visitor, expr);
            }
        }
        ExpressionKind::ArrayRepeat { value, count } => {
            walk_expression(visitor, value);
            walk_expression(visitor, count);
        }
        ExpressionKind::TupleInit(exprs) => {
            for expr in exprs {
                walk_expression(visitor, expr);
            }
        }
        ExpressionKind::AddressOf(expr) | ExpressionKind::Dereference(expr) => {
            walk_expression(visitor, expr);
        }
        ExpressionKind::Cast { expr, target_type } => {
            walk_expression(visitor, expr);
            walk_type(visitor, target_type);
        }
        ExpressionKind::TypeCheck { expr, check_type } => {
            walk_expression(visitor, expr);
            walk_type(visitor, check_type);
        }
        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            walk_expression(visitor, condition);
            walk_expression(visitor, then_expr);
            walk_expression(visitor, else_expr);
        }
        ExpressionKind::Assignment { target, value }
        | ExpressionKind::CompoundAssignment { target, value, .. } => {
            walk_expression(visitor, target);
            walk_expression(visitor, value);
        }
        ExpressionKind::PostIncrement(expr)
        | ExpressionKind::PostDecrement(expr)
        | ExpressionKind::PreIncrement(expr)
        | ExpressionKind::PreDecrement(expr) => {
            walk_expression(visitor, expr);
        }
        ExpressionKind::Await { future, timeout } => {
            walk_expression(visitor, future);
            if let Some(t) = timeout {
                walk_expression(visitor, t);
            }
        }
        ExpressionKind::StringInterpolation(parts) => {
            for part in parts {
                if let StringPart::Expression(expr) = part {
                    walk_expression(visitor, expr);
                }
            }
        }
        ExpressionKind::ScopedPath { namespace, name: _ } => {
            walk_expression(visitor, namespace);
        }
        ExpressionKind::AsyncBlock(block) | ExpressionKind::Block(block) => {
            walk_block(visitor, block);
        }
        ExpressionKind::Lambda {
            params: _,
            body,
            is_async: _,
        } => match body {
            LambdaBody::Expression(expr) => walk_expression(visitor, expr),
            LambdaBody::Block(block) => walk_block(visitor, block),
        },
        ExpressionKind::Match { value, arms } => {
            walk_expression(visitor, value);
            for arm in arms {
                use super::walk_pattern;
                walk_pattern(visitor, &arm.pattern);
                walk_expression(visitor, &arm.body);
            }
        }
        ExpressionKind::ArenaAllocate { args, .. } => {
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        ExpressionKind::RefcountIncrement { object }
        | ExpressionKind::RefcountDecrement { object } => {
            walk_expression(visitor, object);
        }
        // Literals and simple identifiers don't have sub-nodes
        _ => {}
    }
}

pub fn walk_type(visitor: &mut dyn AstVisitor, ty: &AxleType) {
    visitor.visit_type(ty);
    match ty {
        AxleType::Pointer(Some(inner)) => {
            walk_type(visitor, inner);
        }
        AxleType::Pointer(None) => {}
        AxleType::Array { element_type, .. } => {
            walk_type(visitor, element_type);
        }
        AxleType::Nullable(inner) => {
            walk_type(visitor, inner);
        }
        AxleType::Tuple(types) => {
            for ty in types {
                walk_type(visitor, ty);
            }
        }
        AxleType::Named { generic_args, .. } => {
            for arg in generic_args {
                walk_type(visitor, arg);
            }
        }
        AxleType::Future(inner) => {
            walk_type(visitor, inner);
        }
        AxleType::AsyncFuture(inner) => {
            walk_type(visitor, inner);
        }
        AxleType::Function {
            params,
            return_type,
            is_async: _,
            is_variadic: _,
        } => {
            for param in params {
                walk_type(visitor, param);
            }
            walk_type(visitor, return_type);
        }
        // Primitive types don't have sub-nodes
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::declaration::{Declaration, FunctionDecl};
    use crate::statement::Block;
    use axle_common::NodeId;
    use axle_diagnostics::Span;

    struct CountingVisitor {
        expression_count: usize,
        type_count: usize,
    }

    impl AstVisitor for CountingVisitor {
        fn visit_program(&mut self, _: &crate::program::Program) {}
        fn visit_declaration(&mut self, _: &Declaration) {}
        fn visit_function(&mut self, _: &FunctionDecl) {}
        fn visit_class(&mut self, _: &crate::declaration::ClassDecl) {}
        fn visit_struct(&mut self, _: &crate::declaration::StructDecl) {}
        fn visit_interface(&mut self, _: &crate::declaration::InterfaceDecl) {}
        fn visit_statement(&mut self, _: &crate::statement::Statement) {}
        fn visit_expression(&mut self, _: &Expression) {
            self.expression_count += 1;
        }
        fn visit_type(&mut self, _: &AxleType) {
            self.type_count += 1;
        }
        fn visit_block(&mut self, _: &Block) {}
    }

    #[test]
    fn test_walk_expression() {
        let expr = Expression::new(
            ExpressionKind::IntLiteral(42),
            Span::new(0, 2),
            NodeId::new(0),
        );
        let mut visitor = CountingVisitor {
            expression_count: 0,
            type_count: 0,
        };
        walk_expression(&mut visitor, &expr);
        assert_eq!(visitor.expression_count, 1);
    }
}

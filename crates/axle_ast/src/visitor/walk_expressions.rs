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
        ExpressionKind::MethodCall { object, args, .. }
        | ExpressionKind::SafeMethodCall { object, args, .. } => {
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
        ExpressionKind::Await(future) => {
            walk_expression(visitor, future);
        }
        ExpressionKind::TryPropagate(inner) => {
            walk_expression(visitor, inner);
        }
        ExpressionKind::CatchExpr { body, handler, .. } => {
            walk_expression(visitor, body);
            walk_block(visitor, handler);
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
        // The scrutinee is the matched type; each arm carries a type
        // pattern (with its own type references) and, for `Expr` arms, a
        // value body. `Unsupported` arms hold only a message string.
        ExpressionKind::MatchType { scrutinee, arms } => {
            walk_type(visitor, scrutinee);
            for arm in arms {
                super::walk_type_pattern(visitor, &arm.pattern);
                if let crate::expression::MatchTypeBody::Expr(e) = &arm.body {
                    walk_expression(visitor, e);
                }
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
        // Leaves: literals and simple identifiers carry no sub-nodes.
        // Enumerated explicitly (no `_`) so a future sub-node-bearing
        // variant breaks the build instead of being silently skipped.
        ExpressionKind::IntLiteral(_)
        | ExpressionKind::FloatLiteral(_)
        | ExpressionKind::StringLiteral(_)
        | ExpressionKind::CharLiteral(_)
        | ExpressionKind::BoolLiteral(_)
        | ExpressionKind::NullLiteral
        | ExpressionKind::Identifier(_)
        | ExpressionKind::SelfExpr
        | ExpressionKind::Error => {}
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
        AxleType::Task(inner) => {
            walk_type(visitor, inner);
        }
        AxleType::Future(inner) => {
            walk_type(visitor, inner);
        }
        AxleType::Range(inner) => {
            walk_type(visitor, inner);
        }
        AxleType::Simd { lane, lanes: _ } => {
            walk_type(visitor, lane);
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
        // Primitive / sentinel types carry no sub-nodes. Enumerated
        // explicitly (no `_`) so a future composite type breaks the
        // build instead of having its inner type silently skipped.
        AxleType::I8
        | AxleType::I16
        | AxleType::I32
        | AxleType::I64
        | AxleType::F32
        | AxleType::F64
        | AxleType::Boolean
        | AxleType::Char
        | AxleType::String
        | AxleType::Void
        | AxleType::Inferred
        | AxleType::Error => {}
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
    fn test_walk_expression_leaf_visits_once() {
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

    #[test]
    fn test_walk_expression_composite_visits_subexpressions() {
        let inner = Expression::new(
            ExpressionKind::IntLiteral(7),
            Span::new(0, 1),
            NodeId::new(1),
        );
        let expr = Expression::new(
            ExpressionKind::AddressOf(Box::new(inner)),
            Span::new(0, 2),
            NodeId::new(0),
        );
        let mut visitor = CountingVisitor {
            expression_count: 0,
            type_count: 0,
        };
        walk_expression(&mut visitor, &expr);
        // Outer AddressOf plus its inner IntLiteral leaf.
        assert_eq!(visitor.expression_count, 2);
    }

    #[test]
    fn test_walk_type_range_visits_inner() {
        let range = AxleType::Range(Box::new(AxleType::I32));
        let mut visitor = CountingVisitor {
            expression_count: 0,
            type_count: 0,
        };
        walk_type(&mut visitor, &range);
        // Range itself plus its inner element type.
        assert_eq!(visitor.type_count, 2);
    }

    #[test]
    fn test_walk_type_simd_visits_lane() {
        let simd = AxleType::Simd {
            lane: Box::new(AxleType::F32),
            lanes: 4,
        };
        let mut visitor = CountingVisitor {
            expression_count: 0,
            type_count: 0,
        };
        walk_type(&mut visitor, &simd);
        // Simd itself plus its lane element type.
        assert_eq!(visitor.type_count, 2);
    }

    #[test]
    fn test_walk_type_primitive_visits_once() {
        let mut visitor = CountingVisitor {
            expression_count: 0,
            type_count: 0,
        };
        walk_type(&mut visitor, &AxleType::I64);
        assert_eq!(visitor.type_count, 1);
    }
}

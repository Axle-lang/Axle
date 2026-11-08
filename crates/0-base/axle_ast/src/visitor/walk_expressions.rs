use super::{walk_block, AstVisitor};
use crate::expression::{Expression, ExpressionKind, LambdaBody, MatchTypeBody, StringPart};
use crate::types::AxleType;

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
        // The label is not a child; only the value it labels is walked, so a
        // named argument is visited exactly as the same argument written
        // positionally.
        ExpressionKind::NamedArg { value, .. } => walk_expression(visitor, value),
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
        ExpressionKind::NewArray {
            element_type,
            count,
        } => {
            walk_type(visitor, element_type);
            walk_expression(visitor, count);
        }
        ExpressionKind::Share(inner)
        | ExpressionKind::Unshare(inner)
        | ExpressionKind::Downgrade(inner)
        | ExpressionKind::Upgrade(inner) => walk_expression(visitor, inner),
        ExpressionKind::Malloc { target_type, count } => {
            walk_type(visitor, target_type);
            walk_expression(visitor, count);
        }
        // Both measurements name a type and hold no sub-expression. The
        // field of an `offsetof` is a name resolved against that type, not
        // a binding, so there is nothing under it for a walk to reach.
        ExpressionKind::SizeOf(target_type) | ExpressionKind::OffsetOf { target_type, .. } => {
            walk_type(visitor, target_type);
        }
        ExpressionKind::New { args, .. } => {
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        ExpressionKind::Spawn(expr) => {
            walk_expression(visitor, expr);
        }
        ExpressionKind::StructInit { fields, spread, .. } => {
            for field in fields {
                walk_expression(visitor, &field.value);
            }
            // Walked last, matching the order the desugar evaluates in: the
            // written fields, then the base the rest are read from.
            if let Some(base) = spread {
                walk_expression(visitor, base);
            }
        }
        ExpressionKind::ArrayInit(exprs) => {
            for expr in exprs {
                walk_expression(visitor, expr);
            }
        }
        ExpressionKind::Spread(inner) => {
            walk_expression(visitor, inner);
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
        ExpressionKind::AwaitAll(futures) => {
            walk_expression(visitor, futures);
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
        ExpressionKind::ScopedPath {
            namespace,
            name: _,
            generic_args: _,
        } => {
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
                // The guard (`pat if cond => body`) runs after the pattern
                // binds and before the body; its condition is a real
                // sub-expression a pass must see, so descend into it.
                if let Some(guard) = &arm.guard {
                    walk_expression(visitor, guard);
                }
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
                if let MatchTypeBody::Expr(e) = &arm.body {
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
        AxleType::Tuple(types, _) => {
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
            abi: _,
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
        | AxleType::U8
        | AxleType::U16
        | AxleType::U32
        | AxleType::U64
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
    use axle_common::NodeId;
    use axle_diagnostics::Span;

    use super::*;
    use crate::declaration::{ClassDecl, Declaration, FunctionDecl, StructDecl, TypePattern};
    use crate::expression::{BinaryOp, FieldInit, MatchTypeArm, UnaryOp};
    use crate::pattern::Pattern;
    use crate::program::Program;
    use crate::statement::{Block, MatchArm, Statement, StatementKind};

    struct CountingVisitor {
        expression_count: usize,
        type_count: usize,
    }

    impl AstVisitor for CountingVisitor {
        fn visit_program(&mut self, _: &Program) {}
        fn visit_declaration(&mut self, _: &Declaration) {}
        fn visit_function(&mut self, _: &FunctionDecl) {}
        fn visit_class(&mut self, _: &ClassDecl) {}
        fn visit_struct(&mut self, _: &StructDecl) {}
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

    // ── Content-recording visitor: proves "which, in what order" and not
    // only "how many". Each event embeds the visited node's own payload, so
    // a walk that skips, reorders or misvisits a child changes the recorded
    // sequence rather than only its length.

    #[derive(Default)]
    struct TaggingVisitor {
        events: Vec<String>,
    }

    fn tag(expr: &Expression) -> String {
        match &expr.kind {
            ExpressionKind::IntLiteral(n) => n.to_string(),
            ExpressionKind::Identifier(s) => s.clone(),
            ExpressionKind::BoolLiteral(b) => b.to_string(),
            _ => "?".to_string(),
        }
    }

    impl AstVisitor for TaggingVisitor {
        fn visit_program(&mut self, _: &Program) {}
        fn visit_declaration(&mut self, _: &Declaration) {}
        fn visit_function(&mut self, _: &FunctionDecl) {}
        fn visit_class(&mut self, _: &ClassDecl) {}
        fn visit_struct(&mut self, _: &StructDecl) {}
        fn visit_statement(&mut self, _: &crate::statement::Statement) {
            self.events.push("stmt".to_string());
        }
        fn visit_expression(&mut self, expr: &Expression) {
            self.events.push(format!("e:{}", tag(expr)));
        }
        fn visit_type(&mut self, ty: &AxleType) {
            self.events.push(format!("t:{}", ty));
        }
        fn visit_block(&mut self, block: &Block) {
            self.events
                .push(format!("block:{}", block.statements.len()));
        }
    }

    fn int(n: i128) -> Expression {
        Expression::new(
            ExpressionKind::IntLiteral(n),
            Span::new(0, 1),
            NodeId::new(0),
        )
    }

    fn ident(name: &str) -> Expression {
        Expression::new(
            ExpressionKind::Identifier(name.to_string()),
            Span::new(0, 1),
            NodeId::new(0),
        )
    }

    #[test]
    fn test_walk_expression_binary_visits_left_then_right() {
        let expr = Expression::new(
            ExpressionKind::Binary {
                left: Box::new(int(1)),
                op: BinaryOp::Add,
                right: Box::new(int(2)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:1".to_string(), "e:2".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_unary_visits_operand() {
        let expr = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(int(5)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(v.events, vec!["e:?".to_string(), "e:5".to_string()]);
    }

    #[test]
    fn test_walk_expression_field_access_variants_all_visit_object() {
        for kind in [
            ExpressionKind::FieldAccess {
                object: Box::new(int(1)),
                field: "f".to_string(),
            },
            ExpressionKind::SafeFieldAccess {
                object: Box::new(int(2)),
                field: "f".to_string(),
            },
            ExpressionKind::TupleAccess {
                object: Box::new(int(3)),
                index: 0,
            },
        ] {
            let expr = Expression::new(kind, Span::new(0, 1), NodeId::new(0));
            let mut v = TaggingVisitor::default();
            walk_expression(&mut v, &expr);
            assert_eq!(v.events.len(), 2, "expected outer + object to be visited");
        }
    }

    #[test]
    fn test_walk_expression_index_access_visits_object_then_index() {
        let expr = Expression::new(
            ExpressionKind::IndexAccess {
                object: Box::new(ident("arr")),
                index: Box::new(int(3)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:arr".to_string(), "e:3".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_function_call_visits_callee_then_each_arg_in_order() {
        let expr = Expression::new(
            ExpressionKind::FunctionCall {
                callee: Box::new(ident("f")),
                args: vec![int(1), int(2)],
                generic_args: vec![],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "e:f".to_string(),
                "e:1".to_string(),
                "e:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_expression_function_call_with_no_args_visits_callee_only() {
        let expr = Expression::new(
            ExpressionKind::FunctionCall {
                callee: Box::new(ident("f")),
                args: vec![],
                generic_args: vec![],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(v.events, vec!["e:?".to_string(), "e:f".to_string()]);
    }

    #[test]
    fn test_walk_expression_method_call_variants_visit_object_then_args() {
        let expr = Expression::new(
            ExpressionKind::MethodCall {
                object: Box::new(ident("obj")),
                method: "m".to_string(),
                method_span: Span::new(0, 1),
                args: vec![int(1)],
                generic_args: vec![],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:obj".to_string(), "e:1".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_malloc_visits_target_type_then_count() {
        let expr = Expression::new(
            ExpressionKind::Malloc {
                target_type: AxleType::I32,
                count: Box::new(int(4)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "t:i32".to_string(), "e:4".to_string()]
        );
    }

    /// `new T[count]` names its element type and then its count, in that order.
    #[test]
    fn test_walk_expression_new_array_visits_element_type_then_count() {
        let expr = Expression::new(
            ExpressionKind::NewArray {
                element_type: AxleType::I32,
                count: Box::new(int(4)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "t:i32".to_string(), "e:4".to_string()]
        );
    }

    /// Each ownership verb holds exactly one operand and the walk reaches it:
    /// a verb the walk skipped would hide every name under it from resolution,
    /// the formatter and the editor.
    #[test]
    fn test_walk_expression_ownership_verbs_visit_their_operand() {
        let verbs: [fn(Box<Expression>) -> ExpressionKind; 4] = [
            ExpressionKind::Share,
            ExpressionKind::Unshare,
            ExpressionKind::Downgrade,
            ExpressionKind::Upgrade,
        ];
        for build in verbs {
            let expr = Expression::new(build(Box::new(int(7))), Span::new(0, 1), NodeId::new(0));
            let mut v = TaggingVisitor::default();
            walk_expression(&mut v, &expr);
            assert_eq!(v.events, vec!["e:?".to_string(), "e:7".to_string()]);
        }
    }

    #[test]
    fn test_walk_expression_nested_ownership_verbs_reach_the_innermost_operand() {
        let inner = Expression::new(
            ExpressionKind::Downgrade(Box::new(int(3))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let expr = Expression::new(
            ExpressionKind::Upgrade(Box::new(inner)),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:?".to_string(), "e:3".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_new_visits_each_arg_in_order() {
        let expr = Expression::new(
            ExpressionKind::New {
                class_name: "Point".to_string(),
                args: vec![int(1), int(2)],
                generic_args: vec![],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:1".to_string(), "e:2".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_spawn_visits_inner() {
        let expr = Expression::new(
            ExpressionKind::Spawn(Box::new(int(1))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(v.events, vec!["e:?".to_string(), "e:1".to_string()]);
    }

    #[test]
    fn test_walk_expression_struct_init_visits_each_field_value_in_order() {
        let expr = Expression::new(
            ExpressionKind::StructInit {
                name: "Point".to_string(),
                name_span: Span::new(0, 1),
                spread: None,
                fields: vec![
                    FieldInit {
                        name: "x".to_string(),
                        value: int(1),
                        span: Span::new(0, 1),
                        shorthand: false,
                    },
                    FieldInit {
                        name: "y".to_string(),
                        value: int(2),
                        span: Span::new(0, 1),
                        shorthand: false,
                    },
                ],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:1".to_string(), "e:2".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_array_init_visits_each_element_in_order() {
        let expr = Expression::new(
            ExpressionKind::ArrayInit(vec![int(1), int(2), int(3)]),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "e:1".to_string(),
                "e:2".to_string(),
                "e:3".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_expression_array_repeat_visits_value_then_count() {
        let expr = Expression::new(
            ExpressionKind::ArrayRepeat {
                value: Box::new(int(0)),
                count: Box::new(int(10)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:0".to_string(), "e:10".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_tuple_init_visits_each_element_in_order() {
        let expr = Expression::new(
            ExpressionKind::TupleInit(vec![int(1), int(2)]),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:1".to_string(), "e:2".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_dereference_visits_inner() {
        let expr = Expression::new(
            ExpressionKind::Dereference(Box::new(int(9))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(v.events, vec!["e:?".to_string(), "e:9".to_string()]);
    }

    #[test]
    fn test_walk_expression_cast_visits_expr_then_target_type() {
        let expr = Expression::new(
            ExpressionKind::Cast {
                expr: Box::new(int(1)),
                target_type: AxleType::F64,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:1".to_string(), "t:f64".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_type_check_visits_expr_then_check_type() {
        let expr = Expression::new(
            ExpressionKind::TypeCheck {
                expr: Box::new(int(1)),
                check_type: AxleType::Boolean,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:1".to_string(), "t:bool".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_ternary_visits_condition_then_and_else_in_order() {
        let expr = Expression::new(
            ExpressionKind::Ternary {
                condition: Box::new(int(0)),
                then_expr: Box::new(int(1)),
                else_expr: Box::new(int(2)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "e:0".to_string(),
                "e:1".to_string(),
                "e:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_expression_assignment_and_compound_assignment_visit_target_then_value() {
        let assign = Expression::new(
            ExpressionKind::Assignment {
                target: Box::new(ident("x")),
                value: Box::new(int(1)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let compound = Expression::new(
            ExpressionKind::CompoundAssignment {
                target: Box::new(ident("y")),
                op: BinaryOp::Add,
                value: Box::new(int(2)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &assign);
        walk_expression(&mut v, &compound);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "e:x".to_string(),
                "e:1".to_string(),
                "e:?".to_string(),
                "e:y".to_string(),
                "e:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_expression_inc_dec_variants_all_visit_their_operand() {
        for kind in [
            ExpressionKind::PostIncrement(Box::new(int(1))),
            ExpressionKind::PostDecrement(Box::new(int(2))),
            ExpressionKind::PreIncrement(Box::new(int(3))),
            ExpressionKind::PreDecrement(Box::new(int(4))),
        ] {
            let expr = Expression::new(kind, Span::new(0, 1), NodeId::new(0));
            let mut v = TaggingVisitor::default();
            walk_expression(&mut v, &expr);
            assert_eq!(v.events.len(), 2, "expected outer + operand to be visited");
        }
    }

    #[test]
    fn test_walk_expression_await_visits_its_operand() {
        let await_expr = Expression::new(
            ExpressionKind::Await(Box::new(int(1))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &await_expr);
        assert_eq!(v.events, vec!["e:?".to_string(), "e:1".to_string()]);
    }

    #[test]
    fn test_walk_expression_catch_expr_visits_body_then_handler_block() {
        let expr = Expression::new(
            ExpressionKind::CatchExpr {
                body: Box::new(int(1)),
                binding: Some("e".to_string()),
                handler: Block::new(
                    vec![Statement::new(
                        StatementKind::Expression(int(2)),
                        Span::new(0, 1),
                        NodeId::new(0),
                    )],
                    Span::new(0, 1),
                ),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "e:1".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "e:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_expression_string_interpolation_visits_only_expression_parts() {
        let expr = Expression::new(
            ExpressionKind::StringInterpolation(vec![
                StringPart::Literal("hello ".to_string()),
                StringPart::Expression(Box::new(ident("name"))),
                StringPart::Literal("!".to_string()),
            ]),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        // Literal parts carry no expression node; only the interpolated
        // `name` identifier is walked.
        assert_eq!(v.events, vec!["e:?".to_string(), "e:name".to_string()]);
    }

    #[test]
    fn test_walk_expression_scoped_path_visits_namespace_not_name() {
        let expr = Expression::new(
            ExpressionKind::ScopedPath {
                namespace: Box::new(ident("Color")),
                name: "Red".to_string(),
                generic_args: Vec::new(),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(v.events, vec!["e:?".to_string(), "e:Color".to_string()]);
    }

    #[test]
    fn test_walk_expression_async_block_and_block_visit_the_inner_block() {
        let inner = Block::new(
            vec![Statement::new(
                StatementKind::Expression(int(1)),
                Span::new(0, 1),
                NodeId::new(0),
            )],
            Span::new(0, 1),
        );
        let async_expr = Expression::new(
            ExpressionKind::AsyncBlock(inner.clone()),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let block_expr = Expression::new(
            ExpressionKind::Block(inner),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &async_expr);
        walk_expression(&mut v, &block_expr);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "e:1".to_string(),
                "e:?".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "e:1".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_expression_lambda_expression_body_visits_the_expression() {
        let expr = Expression::new(
            ExpressionKind::Lambda {
                params: vec![],
                body: LambdaBody::Expression(Box::new(int(1))),
                is_async: false,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(v.events, vec!["e:?".to_string(), "e:1".to_string()]);
    }

    #[test]
    fn test_walk_expression_lambda_block_body_visits_the_block() {
        let expr = Expression::new(
            ExpressionKind::Lambda {
                params: vec![],
                body: LambdaBody::Block(Block::new(
                    vec![Statement::new(
                        StatementKind::Expression(int(1)),
                        Span::new(0, 1),
                        NodeId::new(0),
                    )],
                    Span::new(0, 1),
                )),
                is_async: false,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "e:1".to_string()
            ]
        );
    }

    #[test]
    fn test_walk_expression_match_visits_value_then_each_arm_pattern_and_body() {
        let expr = Expression::new(
            ExpressionKind::Match {
                value: Box::new(ident("x")),
                arms: vec![MatchArm {
                    pattern: Pattern::Literal(int(1)),
                    guard: None,
                    body: int(2),
                    span: Span::new(0, 1),
                }],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "e:x".to_string(),
                "e:1".to_string(), // arm pattern's literal expression
                "e:2".to_string(), // arm body
            ]
        );
    }

    /// A guarded arm's condition is a real sub-expression. This proves the
    /// walk descends into it between the pattern and the body — deleting the
    /// `if let Some(guard)` descent in `walk_expression` turns this red.
    #[test]
    fn test_walk_expression_match_guarded_arm_visits_pattern_guard_then_body() {
        let expr = Expression::new(
            ExpressionKind::Match {
                value: Box::new(ident("x")),
                arms: vec![MatchArm {
                    pattern: Pattern::Binding("n".to_string()),
                    guard: Some(ident("cond")),
                    body: int(2),
                    span: Span::new(0, 1),
                }],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "e:x".to_string(),
                "e:cond".to_string(), // arm guard condition
                "e:2".to_string(),    // arm body
            ]
        );
    }

    #[test]
    fn test_walk_expression_match_type_visits_scrutinee_then_each_arm_expr_body() {
        let expr = Expression::new(
            ExpressionKind::MatchType {
                scrutinee: Box::new(AxleType::I32),
                arms: vec![
                    MatchTypeArm {
                        pattern: TypePattern::Type(AxleType::I32),
                        body: MatchTypeBody::Expr(Box::new(int(1))),
                        span: Span::new(0, 1),
                    },
                    MatchTypeArm {
                        pattern: TypePattern::Wildcard,
                        body: MatchTypeBody::Unsupported("nope".to_string()),
                        span: Span::new(0, 1),
                    },
                ],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "t:i32".to_string(), // scrutinee
                "t:i32".to_string(), // arm 1 pattern type
                "e:1".to_string(),   // arm 1 Expr body
                                     // arm 2 is Wildcard (no type) and Unsupported (no expression) — no events.
            ]
        );
    }

    #[test]
    fn test_walk_expression_arena_allocate_visits_each_arg_in_order() {
        let expr = Expression::new(
            ExpressionKind::ArenaAllocate {
                class_name: "Point".to_string(),
                args: vec![int(1), int(2)],
                generic_args: vec![],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &expr);
        assert_eq!(
            v.events,
            vec!["e:?".to_string(), "e:1".to_string(), "e:2".to_string()]
        );
    }

    #[test]
    fn test_walk_expression_refcount_increment_and_decrement_visit_object() {
        let inc = Expression::new(
            ExpressionKind::RefcountIncrement {
                object: Box::new(int(1)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let dec = Expression::new(
            ExpressionKind::RefcountDecrement {
                object: Box::new(int(2)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = TaggingVisitor::default();
        walk_expression(&mut v, &inc);
        walk_expression(&mut v, &dec);
        assert_eq!(
            v.events,
            vec![
                "e:?".to_string(),
                "e:1".to_string(),
                "e:?".to_string(),
                "e:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_type_pointer_some_visits_inner_pointer_none_visits_nothing_extra() {
        let mut v = TaggingVisitor::default();
        walk_type(&mut v, &AxleType::Pointer(Some(Box::new(AxleType::I32))));
        walk_type(&mut v, &AxleType::Pointer(None));
        assert_eq!(
            v.events,
            vec![
                "t:ptr<i32>".to_string(),
                "t:i32".to_string(),
                "t:ptr".to_string()
            ]
        );
    }

    #[test]
    fn test_walk_type_array_visits_element_type() {
        let mut v = TaggingVisitor::default();
        walk_type(
            &mut v,
            &AxleType::Array {
                element_type: Box::new(AxleType::String),
                size: Some(3),
            },
        );
        assert_eq!(
            v.events,
            vec!["t:String[3]".to_string(), "t:String".to_string()]
        );
    }

    #[test]
    fn test_walk_type_nullable_visits_inner() {
        let mut v = TaggingVisitor::default();
        walk_type(&mut v, &AxleType::Nullable(Box::new(AxleType::I32)));
        assert_eq!(v.events, vec!["t:i32?".to_string(), "t:i32".to_string()]);
    }

    #[test]
    fn test_walk_type_tuple_visits_each_element_in_order() {
        let mut v = TaggingVisitor::default();
        walk_type(
            &mut v,
            &AxleType::Tuple(vec![AxleType::I32, AxleType::Boolean], vec![None, None]),
        );
        assert_eq!(
            v.events,
            vec![
                "t:(i32, bool)".to_string(),
                "t:i32".to_string(),
                "t:bool".to_string()
            ]
        );
    }

    #[test]
    fn test_walk_type_named_visits_each_generic_arg_in_order() {
        let mut v = TaggingVisitor::default();
        walk_type(
            &mut v,
            &AxleType::Named {
                name: "Map".to_string(),
                generic_args: vec![AxleType::String, AxleType::I32],
                is_dyn: false,
            },
        );
        assert_eq!(
            v.events,
            vec![
                "t:Map<String, i32>".to_string(),
                "t:String".to_string(),
                "t:i32".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_type_named_with_no_generic_args_visits_marker_only() {
        let mut v = TaggingVisitor::default();
        walk_type(
            &mut v,
            &AxleType::Named {
                name: "Point".to_string(),
                generic_args: vec![],
                is_dyn: false,
            },
        );
        assert_eq!(v.events, vec!["t:Point".to_string()]);
    }

    #[test]
    fn test_walk_type_future_visits_its_inner_type() {
        let mut v = TaggingVisitor::default();
        walk_type(&mut v, &AxleType::Future(Box::new(AxleType::I32)));
        assert_eq!(
            v.events,
            vec!["t:Future<i32>".to_string(), "t:i32".to_string()]
        );
    }

    #[test]
    fn test_walk_type_function_visits_each_param_then_return_type_in_order() {
        let mut v = TaggingVisitor::default();
        walk_type(
            &mut v,
            &AxleType::Function {
                params: vec![AxleType::I32, AxleType::Boolean],
                return_type: Box::new(AxleType::String),
                is_async: false,
                is_variadic: false,
                abi: None,
            },
        );
        assert_eq!(
            v.events,
            vec![
                "t:fn(i32, bool): String".to_string(),
                "t:i32".to_string(),
                "t:bool".to_string(),
                "t:String".to_string(),
            ]
        );
    }
}

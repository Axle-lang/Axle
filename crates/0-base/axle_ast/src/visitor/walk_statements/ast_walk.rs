//! Full AST recursion for statements / blocks / patterns against
//! [`super::super::AstVisitor`].

use super::super::{walk_declaration, walk_expression, walk_type, AstVisitor};
use crate::pattern::Pattern;
use crate::statement::{Block, Statement, StatementKind};

pub fn walk_block(visitor: &mut dyn AstVisitor, block: &Block) {
    visitor.visit_block(block);
    for stmt in &block.statements {
        walk_statement(visitor, stmt);
    }
}

pub fn walk_statement(visitor: &mut dyn AstVisitor, stmt: &Statement) {
    visitor.visit_statement(stmt);
    match &stmt.kind {
        // A destructuring binding has no type annotation to walk — each
        // name's type is the element's — so only the initialiser is a
        // child.
        StatementKind::Destructure(d) => walk_expression(visitor, &d.initializer),
        StatementKind::VariableDecl(var) => {
            if let Some(ty) = &var.var_type {
                walk_type(visitor, ty);
            }
            if let Some(init) = &var.initializer {
                walk_expression(visitor, init);
            }
        }
        StatementKind::Expression(expr) => {
            walk_expression(visitor, expr);
        }
        StatementKind::Return(Some(expr)) => {
            walk_expression(visitor, expr);
        }
        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => {
            walk_expression(visitor, condition);
            walk_block(visitor, then_block);
            if let Some(else_blk) = else_block {
                walk_block(visitor, else_blk);
            }
            if let Some(else_if_stmt) = else_if {
                walk_statement(visitor, else_if_stmt);
            }
        }
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
            vectorize_hint: _,
        } => {
            if let Some(init_stmt) = init {
                walk_statement(visitor, init_stmt);
            }
            if let Some(cond) = condition {
                walk_expression(visitor, cond);
            }
            if let Some(upd) = update {
                walk_expression(visitor, upd);
            }
            walk_block(visitor, body);
        }
        StatementKind::ForOf { iterable, body, .. } => {
            walk_expression(visitor, iterable);
            walk_block(visitor, body);
        }
        StatementKind::While {
            condition,
            body,
            vectorize_hint: _,
        } => {
            walk_expression(visitor, condition);
            walk_block(visitor, body);
        }
        StatementKind::DoWhile {
            body,
            condition,
            vectorize_hint: _,
        } => {
            walk_block(visitor, body);
            walk_expression(visitor, condition);
        }
        StatementKind::Defer(deferred) => {
            walk_statement(visitor, deferred);
        }
        StatementKind::Free(expr) => {
            walk_expression(visitor, expr);
        }
        StatementKind::Throw(expr) => {
            walk_expression(visitor, expr);
        }
        StatementKind::TryCatch {
            try_block,
            catches,
            finally_block,
        } => {
            walk_block(visitor, try_block);
            for catch in catches {
                walk_block(visitor, &catch.body);
            }
            if let Some(finally_block) = finally_block {
                walk_block(visitor, finally_block);
            }
        }
        StatementKind::TryResources { resources, body } => {
            for resource in resources {
                walk_type(visitor, &resource.resource_type);
                walk_expression(visitor, &resource.initializer);
            }
            walk_block(visitor, body);
        }
        StatementKind::Synchronized { lock, body } => {
            if let Some(lock_expr) = lock {
                walk_expression(visitor, lock_expr);
            }
            walk_block(visitor, body);
        }
        StatementKind::Declaration(decl) => {
            walk_declaration(visitor, decl);
        }
        StatementKind::SuperCall { args } => {
            for arg in args {
                walk_expression(visitor, arg);
            }
        }
        StatementKind::Block(block) => {
            walk_block(visitor, block);
        }
        StatementKind::Unsafe(block) => {
            walk_block(visitor, block);
        }
        StatementKind::Return(None) => {}
        StatementKind::Break => {}
        StatementKind::Continue => {}
    }
}

pub fn walk_pattern(visitor: &mut dyn AstVisitor, pattern: &Pattern) {
    visitor.visit_pattern(pattern);
    match pattern {
        Pattern::Variant { .. } => {}
        Pattern::Literal(expr) => {
            walk_expression(visitor, expr);
        }
        Pattern::Binding(_) | Pattern::Wildcard => {}
        Pattern::Or(alternatives) => {
            for alt in alternatives {
                walk_pattern(visitor, alt);
            }
        }
        Pattern::Range { start, end, .. } => {
            walk_expression(visitor, start);
            walk_expression(visitor, end);
        }
        Pattern::Struct { fields, .. } => {
            for (_, sub) in fields {
                walk_pattern(visitor, sub);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;
    use axle_diagnostics::Span;

    use super::*;
    use crate::declaration::StructDecl;
    use crate::declaration::{
        ClassDecl, Declaration, DeclarationKind, FunctionDecl, Mutability, VariableDecl,
    };
    use crate::expression::{Expression, ExpressionKind};
    use crate::pattern::ForPattern;
    use crate::program::Program;
    use crate::statement::{CatchClause, ResourceDecl};
    use crate::types::AxleType;

    /// Records one tag per `visit_*` call, in call order. `visit_statement`
    /// / `visit_pattern` push a bare marker (their content is opaque to the
    /// recorder); `visit_expression` / `visit_type` / `visit_block` embed
    /// the visited node's own payload so a wrong-child or skipped-child
    /// descent changes the recorded sequence.
    #[derive(Default)]
    struct AstRecorder {
        events: Vec<String>,
    }

    fn expr_tag(expr: &Expression) -> String {
        match &expr.kind {
            ExpressionKind::IntLiteral(n) => n.to_string(),
            ExpressionKind::Identifier(s) => s.clone(),
            _ => "?".to_string(),
        }
    }

    fn pattern_tag(pattern: &Pattern) -> &'static str {
        match pattern {
            Pattern::Variant { .. } => "Variant",
            Pattern::Literal(_) => "Literal",
            Pattern::Binding(_) => "Binding",
            Pattern::Wildcard => "Wildcard",
            Pattern::Or(_) => "Or",
            Pattern::Range { .. } => "Range",
            Pattern::Struct { .. } => "Struct",
        }
    }

    impl AstVisitor for AstRecorder {
        fn visit_program(&mut self, _: &Program) {
            self.events.push("program".to_string());
        }
        fn visit_declaration(&mut self, _: &Declaration) {
            self.events.push("decl".to_string());
        }
        fn visit_function(&mut self, func: &FunctionDecl) {
            self.events.push(format!("func:{}", func.name));
        }
        fn visit_class(&mut self, class: &ClassDecl) {
            self.events.push(format!("class:{}", class.name));
        }
        fn visit_struct(&mut self, _: &StructDecl) {
            self.events.push("struct".to_string());
        }
        fn visit_statement(&mut self, _: &Statement) {
            self.events.push("stmt".to_string());
        }
        fn visit_expression(&mut self, expr: &Expression) {
            self.events.push(format!("expr:{}", expr_tag(expr)));
        }
        fn visit_type(&mut self, ty: &AxleType) {
            self.events.push(format!("type:{}", ty));
        }
        fn visit_block(&mut self, block: &Block) {
            self.events
                .push(format!("block:{}", block.statements.len()));
        }
        fn visit_pattern(&mut self, pattern: &Pattern) {
            self.events
                .push(format!("pattern:{}", pattern_tag(pattern)));
        }
    }

    fn expr_int(n: i128) -> Expression {
        Expression::new(
            ExpressionKind::IntLiteral(n),
            Span::new(0, 1),
            NodeId::new(0),
        )
    }

    fn stmt_expr(n: i128) -> Statement {
        Statement::new(
            StatementKind::Expression(expr_int(n)),
            Span::new(0, 1),
            NodeId::new(0),
        )
    }

    #[test]
    fn test_walk_block_visits_block_then_each_statement_in_order() {
        let block = Block::new(vec![stmt_expr(1), stmt_expr(2)], Span::new(0, 1));
        let mut v = AstRecorder::default();
        walk_block(&mut v, &block);
        assert_eq!(
            v.events,
            vec![
                "block:2".to_string(),
                "stmt".to_string(),
                "expr:1".to_string(),
                "stmt".to_string(),
                "expr:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_block_empty_visits_block_marker_only() {
        let block = Block::empty(Span::new(0, 1));
        let mut v = AstRecorder::default();
        walk_block(&mut v, &block);
        assert_eq!(v.events, vec!["block:0".to_string()]);
    }

    #[test]
    fn test_walk_statement_variable_decl_visits_type_then_initializer() {
        let var = VariableDecl {
            name: "x".to_string(),
            var_type: Some(AxleType::I32),
            initializer: Some(expr_int(1)),
            mutability: Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: Span::new(0, 1),
        };
        let stmt = Statement::new(
            StatementKind::VariableDecl(var),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "type:i32".to_string(),
                "expr:1".to_string()
            ]
        );
    }

    #[test]
    fn test_walk_statement_variable_decl_without_type_or_init_visits_marker_only() {
        let var = VariableDecl {
            name: "x".to_string(),
            var_type: None,
            initializer: None,
            mutability: Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: Span::new(0, 1),
        };
        let stmt = Statement::new(
            StatementKind::VariableDecl(var),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &stmt);
        assert_eq!(v.events, vec!["stmt".to_string()]);
    }

    #[test]
    fn test_walk_statement_if_visits_condition_then_block_and_else_block_in_order() {
        let then_stmt = stmt_expr(1);
        let else_stmt = stmt_expr(2);
        let if_stmt = Statement::new(
            StatementKind::If {
                condition: expr_int(0),
                then_block: Block::new(vec![then_stmt], Span::new(0, 1)),
                else_block: Some(Block::new(vec![else_stmt], Span::new(0, 1))),
                else_if: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &if_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "expr:0".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:1".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_if_without_else_stops_after_then_block() {
        let if_stmt = Statement::new(
            StatementKind::If {
                condition: expr_int(0),
                then_block: Block::new(vec![stmt_expr(1)], Span::new(0, 1)),
                else_block: None,
                else_if: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &if_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "expr:0".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:1".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_if_else_if_chain_recurses_into_the_nested_statement() {
        let inner_if = Statement::new(
            StatementKind::If {
                condition: expr_int(9),
                then_block: Block::new(vec![stmt_expr(8)], Span::new(0, 1)),
                else_block: None,
                else_if: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let outer_if = Statement::new(
            StatementKind::If {
                condition: expr_int(0),
                then_block: Block::new(vec![stmt_expr(1)], Span::new(0, 1)),
                else_block: None,
                else_if: Some(Box::new(inner_if)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &outer_if);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "expr:0".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:1".to_string(),
                "stmt".to_string(),
                "expr:9".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:8".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_for_loop_visits_init_condition_update_and_body_in_order() {
        let init_var = VariableDecl {
            name: "i".to_string(),
            var_type: Some(AxleType::I32),
            initializer: Some(expr_int(0)),
            mutability: Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: Span::new(0, 1),
        };
        let init_stmt = Statement::new(
            StatementKind::VariableDecl(init_var),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let for_stmt = Statement::new(
            StatementKind::ForLoop {
                init: Some(Box::new(init_stmt)),
                condition: Some(expr_int(9)),
                update: Some(expr_int(8)),
                body: Block::new(vec![stmt_expr(7)], Span::new(0, 1)),
                vectorize_hint: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &for_stmt);
        // Unlike `StatementVisitor::visit_for_loop` (which only hands
        // `init` over as a reference), the full `AstVisitor` walk recurses
        // into it exactly like any other statement.
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "stmt".to_string(),
                "type:i32".to_string(),
                "expr:0".to_string(),
                "expr:9".to_string(),
                "expr:8".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:7".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_for_of_visits_iterable_then_body() {
        let for_of = Statement::new(
            StatementKind::ForOf {
                pattern: ForPattern::Identifier("item".to_string()),
                iterable: expr_int(5),
                body: Block::new(vec![stmt_expr(6)], Span::new(0, 1)),
                vectorize_hint: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &for_of);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "expr:5".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:6".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_while_visits_condition_then_body() {
        let while_stmt = Statement::new(
            StatementKind::While {
                condition: expr_int(4),
                body: Block::new(vec![stmt_expr(6)], Span::new(0, 1)),
                vectorize_hint: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &while_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "expr:4".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:6".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_do_while_visits_body_then_condition() {
        let do_while = Statement::new(
            StatementKind::DoWhile {
                body: Block::new(vec![stmt_expr(6)], Span::new(0, 1)),
                condition: expr_int(4),
                vectorize_hint: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &do_while);
        // Order is the opposite of `While`: body first, condition last.
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:6".to_string(),
                "expr:4".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_defer_recurses_into_deferred_statement() {
        let defer_stmt = Statement::new(
            StatementKind::Defer(Box::new(stmt_expr(40))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &defer_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "stmt".to_string(),
                "expr:40".to_string()
            ]
        );
    }

    #[test]
    fn test_walk_statement_free_and_throw_visit_their_expression() {
        let free_stmt = Statement::new(
            StatementKind::Free(expr_int(1)),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let throw_stmt = Statement::new(
            StatementKind::Throw(expr_int(2)),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &free_stmt);
        walk_statement(&mut v, &throw_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "expr:1".to_string(),
                "stmt".to_string(),
                "expr:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_try_catch_visits_try_every_catch_and_finally_in_order() {
        let catch1 = CatchClause {
            exception_types: vec![],
            variable_name: "e1".to_string(),
            body: Block::new(vec![stmt_expr(11)], Span::new(0, 1)),
            span: Span::new(0, 1),
        };
        let catch2 = CatchClause {
            exception_types: vec![],
            variable_name: "e2".to_string(),
            body: Block::new(vec![stmt_expr(12)], Span::new(0, 1)),
            span: Span::new(0, 1),
        };
        let try_stmt = Statement::new(
            StatementKind::TryCatch {
                try_block: Block::new(vec![stmt_expr(10)], Span::new(0, 1)),
                catches: vec![catch1, catch2],
                finally_block: Some(Block::new(vec![stmt_expr(13)], Span::new(0, 1))),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &try_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:10".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:11".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:12".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:13".to_string(),
            ]
        );
    }

    /// `CatchClause::exception_types` is never walked here (unlike, say,
    /// `ResourceDecl::resource_type` a few arms below, or
    /// `TraitMethod::throws` in `walk_declarations.rs`). A pass built on
    /// `AstVisitor` to collect every type reference in the tree (an LSP
    /// hover / bound-verification walk) silently never sees the type named
    /// in `catch e : SomeType`. This test locks in the current gap so a
    /// fix — adding a `walk_type` call for each entry of
    /// `catch.exception_types` — shows up as an intentional change here
    /// rather than a surprise diff.
    #[test]
    fn test_walk_statement_try_catch_does_not_walk_exception_types_documents_gap() {
        let catch = CatchClause {
            exception_types: vec![AxleType::Named {
                name: "MyException".to_string(),
                generic_args: vec![],
                is_dyn: false,
            }],
            variable_name: "e".to_string(),
            body: Block::empty(Span::new(0, 1)),
            span: Span::new(0, 1),
        };
        let try_stmt = Statement::new(
            StatementKind::TryCatch {
                try_block: Block::empty(Span::new(0, 1)),
                catches: vec![catch],
                finally_block: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &try_stmt);
        assert!(
            !v.events.iter().any(|e| e.contains("MyException")),
            "exception_types became reachable; update this test alongside the fix"
        );
    }

    #[test]
    fn test_walk_statement_try_resources_visits_resource_type_initializer_then_body() {
        let resource = ResourceDecl {
            name: "r".to_string(),
            resource_type: AxleType::String,
            initializer: expr_int(5),
            span: Span::new(0, 1),
        };
        let try_res = Statement::new(
            StatementKind::TryResources {
                resources: vec![resource],
                body: Block::new(vec![stmt_expr(6)], Span::new(0, 1)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &try_res);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "type:String".to_string(),
                "expr:5".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:6".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_synchronized_visits_lock_then_body() {
        let sync_stmt = Statement::new(
            StatementKind::Synchronized {
                lock: Some(Box::new(expr_int(20))),
                body: Block::new(vec![stmt_expr(21)], Span::new(0, 1)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &sync_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "expr:20".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:21".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_synchronized_without_lock_visits_body_only() {
        let sync_stmt = Statement::new(
            StatementKind::Synchronized {
                lock: None,
                body: Block::new(vec![stmt_expr(21)], Span::new(0, 1)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &sync_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:21".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_declaration_recurses_into_the_nested_function() {
        let inner_func = FunctionDecl {
            visibility: Default::default(),
            extern_from: None,
            name: "helper".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            return_clause_written: true,
            body: Block::new(vec![stmt_expr(99)], Span::new(0, 1)),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            extern_link: None,
            is_inline: false,
            is_static: false,
            generic_params: vec![],
            annotations: Vec::new(),
        };
        let decl = Declaration::new(
            DeclarationKind::Function(inner_func),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let decl_stmt = Statement::new(
            StatementKind::Declaration(decl),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &decl_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "decl".to_string(),
                "func:helper".to_string(),
                "type:void".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:99".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_super_call_visits_each_argument_in_order() {
        let super_stmt = Statement::new(
            StatementKind::SuperCall {
                args: vec![expr_int(1), expr_int(2)],
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &super_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "expr:1".to_string(),
                "expr:2".to_string()
            ]
        );
    }

    #[test]
    fn test_walk_statement_super_call_with_no_args_visits_marker_only() {
        let super_stmt = Statement::new(
            StatementKind::SuperCall { args: vec![] },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &super_stmt);
        assert_eq!(v.events, vec!["stmt".to_string()]);
    }

    #[test]
    fn test_walk_statement_block_and_unsafe_recurse_into_inner_statements() {
        let block_stmt = Statement::new(
            StatementKind::Block(Box::new(Block::new(vec![stmt_expr(3)], Span::new(0, 1)))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let unsafe_stmt = Statement::new(
            StatementKind::Unsafe(Box::new(Block::new(vec![stmt_expr(4)], Span::new(0, 1)))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &block_stmt);
        walk_statement(&mut v, &unsafe_stmt);
        assert_eq!(
            v.events,
            vec![
                "stmt".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:3".to_string(),
                "stmt".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:4".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_statement_leaf_kinds_visit_marker_only() {
        let mut v = AstRecorder::default();
        walk_statement(
            &mut v,
            &Statement::new(StatementKind::Break, Span::new(0, 1), NodeId::new(0)),
        );
        walk_statement(
            &mut v,
            &Statement::new(StatementKind::Continue, Span::new(0, 1), NodeId::new(0)),
        );
        walk_statement(
            &mut v,
            &Statement::new(StatementKind::Return(None), Span::new(0, 1), NodeId::new(0)),
        );
        assert_eq!(v.events, vec!["stmt".to_string(); 3]);
    }

    #[test]
    fn test_walk_statement_return_some_visits_its_expression() {
        let stmt = Statement::new(
            StatementKind::Return(Some(expr_int(7))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &stmt);
        assert_eq!(v.events, vec!["stmt".to_string(), "expr:7".to_string()]);
    }

    #[test]
    fn test_walk_pattern_literal_visits_its_expression() {
        let pattern = Pattern::Literal(expr_int(42));
        let mut v = AstRecorder::default();
        walk_pattern(&mut v, &pattern);
        assert_eq!(
            v.events,
            vec!["pattern:Literal".to_string(), "expr:42".to_string()]
        );
    }

    #[test]
    fn test_walk_pattern_binding_wildcard_and_variant_visit_marker_only() {
        let mut v = AstRecorder::default();
        walk_pattern(&mut v, &Pattern::Binding("x".to_string()));
        walk_pattern(&mut v, &Pattern::Wildcard);
        walk_pattern(
            &mut v,
            &Pattern::Variant {
                name: "Some".to_string(),
                bindings: vec!["value".to_string()],
            },
        );
        assert_eq!(
            v.events,
            vec![
                "pattern:Binding".to_string(),
                "pattern:Wildcard".to_string(),
                "pattern:Variant".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_pattern_or_descends_into_every_alternative_in_order() {
        let pattern = Pattern::Or(vec![
            Pattern::Binding("a".to_string()),
            Pattern::Wildcard,
            Pattern::Literal(expr_int(7)),
        ]);
        let mut v = AstRecorder::default();
        walk_pattern(&mut v, &pattern);
        assert_eq!(
            v.events,
            vec![
                "pattern:Or".to_string(),
                "pattern:Binding".to_string(),
                "pattern:Wildcard".to_string(),
                "pattern:Literal".to_string(),
                "expr:7".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_pattern_range_visits_start_then_end() {
        let pattern = Pattern::Range {
            start: expr_int(1),
            end: expr_int(10),
            inclusive: true,
        };
        let mut v = AstRecorder::default();
        walk_pattern(&mut v, &pattern);
        assert_eq!(
            v.events,
            vec![
                "pattern:Range".to_string(),
                "expr:1".to_string(),
                "expr:10".to_string()
            ]
        );
    }

    #[test]
    fn test_walk_pattern_struct_visits_each_field_sub_pattern_in_order() {
        let pattern = Pattern::Struct {
            name: "Point".to_string(),
            fields: vec![
                ("x".to_string(), Pattern::Literal(expr_int(0))),
                ("y".to_string(), Pattern::Binding("y_val".to_string())),
            ],
        };
        let mut v = AstRecorder::default();
        walk_pattern(&mut v, &pattern);
        assert_eq!(
            v.events,
            vec![
                "pattern:Struct".to_string(),
                "pattern:Literal".to_string(),
                "expr:0".to_string(),
                "pattern:Binding".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_pattern_struct_with_no_fields_visits_marker_only() {
        let pattern = Pattern::Struct {
            name: "Empty".to_string(),
            fields: vec![],
        };
        let mut v = AstRecorder::default();
        walk_pattern(&mut v, &pattern);
        assert_eq!(v.events, vec!["pattern:Struct".to_string()]);
    }

    /// Unlike `TraitMethod::throws` (walked explicitly in
    /// `walk_declarations::walk_trait`) or `ResourceDecl::resource_type`
    /// (walked above), `FunctionDecl::throws` is never visited by
    /// `walk_function`. A generic-function's declared exception set is
    /// invisible to any pass built purely on `AstVisitor`. This test locks
    /// in the current gap; see the analogous catch-clause gap test above.
    #[test]
    fn test_walk_statement_declaration_function_throws_not_walked_documents_gap() {
        let func = FunctionDecl {
            visibility: Default::default(),
            extern_from: None,
            name: "risky".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            return_clause_written: true,
            body: Block::empty(Span::new(0, 1)),
            throws: vec![AxleType::Named {
                name: "RiskyException".to_string(),
                generic_args: vec![],
                is_dyn: false,
            }],
            is_synchronized: false,
            is_async: false,
            extern_link: None,
            is_inline: false,
            is_static: false,
            generic_params: vec![],
            annotations: Vec::new(),
        };
        let decl = Declaration::new(
            DeclarationKind::Function(func),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let decl_stmt = Statement::new(
            StatementKind::Declaration(decl),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = AstRecorder::default();
        walk_statement(&mut v, &decl_stmt);
        assert!(
            !v.events.iter().any(|e| e.contains("RiskyException")),
            "FunctionDecl::throws became reachable; update this test alongside the fix"
        );
    }
}

//! Focused statement-only visitor surface.
//!
//! `StatementVisitor` is simpler than `AstVisitor` for analyses that
//! only care about statement shape (no expression / type recursion).
//! Pair with [`walk_stmt_tree_with_recursion`] when child-block
//! traversal must happen automatically.

use crate::declaration::{DestructureDecl, VariableDecl};
use crate::pattern::ForPattern;
use crate::statement::{Block, CatchClause, ResourceDecl, Statement, StatementKind};

/// Trait for traversing statements without modifying them.
/// Simpler than `AstVisitor` for focused statement-only analysis.
///
/// # Default Behavior
/// The default method implementations do NOT recurse into child blocks.
/// Use `walk_stmt_tree_with_recursion()` to dispatch AND automatically traverse children.
/// If you override a container method (If, While, etc.), use
/// `walk_stmt_tree_with_recursion()` to visit child statements.
///
/// # Example
/// ```ignore
/// struct MyAnalyzer;
/// impl StatementVisitor for MyAnalyzer {
///     fn visit_return_some(&mut self, expr: &Expression) {
///         // Custom logic: check the returned expression
///     }
///     // Other methods: use default empty implementations
///     // Child traversal happens automatically in walk_stmt_tree_with_recursion()
/// }
/// ```
pub trait StatementVisitor {
    fn visit_variable_decl(&mut self, _var: &VariableDecl) {}
    fn visit_destructure(&mut self, _decl: &DestructureDecl) {}
    fn visit_expression_stmt(&mut self, _expr: &crate::Expression) {}
    fn visit_return_some(&mut self, _expr: &crate::Expression) {}
    fn visit_return_none(&mut self) {}
    fn visit_if(
        &mut self,
        _condition: &crate::Expression,
        _then_block: &Block,
        _else_block: &Option<Block>,
        _else_if: &Option<Box<Statement>>,
    ) {
    }
    fn visit_for_loop(
        &mut self,
        _init: &Option<Box<Statement>>,
        _condition: &Option<crate::Expression>,
        _update: &Option<crate::Expression>,
        _body: &Block,
    ) {
    }
    fn visit_for_of(
        &mut self,
        _pattern: &ForPattern,
        _iterable: &crate::Expression,
        _body: &Block,
    ) {
    }
    fn visit_while(&mut self, _condition: &crate::Expression, _body: &Block) {}
    fn visit_do_while(&mut self, _body: &Block, _condition: &crate::Expression) {}
    fn visit_defer(&mut self, _deferred: &Statement) {}
    fn visit_free(&mut self, _expr: &crate::Expression) {}
    fn visit_throw(&mut self, _expr: &crate::Expression) {}
    fn visit_try_catch(
        &mut self,
        _try_block: &Block,
        _catches: &[CatchClause],
        _finally_block: &Option<Block>,
    ) {
    }
    fn visit_try_resources(&mut self, _resources: &[ResourceDecl], _body: &Block) {}
    fn visit_synchronized(&mut self, _lock: &Option<Box<crate::Expression>>, _body: &Block) {}
    fn visit_declaration(&mut self, _decl: &crate::Declaration) {}
    fn visit_super_call(&mut self, _args: &[crate::Expression]) {}
    fn visit_block(&mut self, _block: &Block) {}
    fn visit_unsafe(&mut self, _block: &Block) {}
    fn visit_break(&mut self) {}
    fn visit_continue(&mut self) {}
}

/// Dispatch statement to appropriate visitor method AND automatically traverse child blocks.
/// This is the recommended entry point for most analyses that need to visit all statements.
///
/// For each compound statement (If, While, Switch, etc.), automatically visits all child
/// blocks even if the visitor doesn't explicitly override the method.
pub fn walk_stmt_tree_with_recursion(visitor: &mut dyn StatementVisitor, stmt: &Statement) {
    walk_stmt_tree(visitor, stmt);

    // Auto-traverse children for compound statements
    match &stmt.kind {
        StatementKind::If {
            then_block,
            else_block,
            else_if,
            ..
        } => {
            for child in &then_block.statements {
                walk_stmt_tree_with_recursion(visitor, child);
            }
            if let Some(else_b) = else_block {
                for child in &else_b.statements {
                    walk_stmt_tree_with_recursion(visitor, child);
                }
            }
            if let Some(else_if_stmt) = else_if {
                walk_stmt_tree_with_recursion(visitor, else_if_stmt);
            }
        }
        StatementKind::ForLoop { body, .. }
        | StatementKind::ForOf { body, .. }
        | StatementKind::While { body, .. } => {
            for child in &body.statements {
                walk_stmt_tree_with_recursion(visitor, child);
            }
        }
        StatementKind::DoWhile { body, .. } => {
            for child in &body.statements {
                walk_stmt_tree_with_recursion(visitor, child);
            }
        }
        StatementKind::TryCatch {
            try_block,
            catches,
            finally_block,
        } => {
            for child in &try_block.statements {
                walk_stmt_tree_with_recursion(visitor, child);
            }
            for catch in catches {
                for child in &catch.body.statements {
                    walk_stmt_tree_with_recursion(visitor, child);
                }
            }
            if let Some(finally_block) = finally_block {
                for child in &finally_block.statements {
                    walk_stmt_tree_with_recursion(visitor, child);
                }
            }
        }
        StatementKind::TryResources { body, .. } => {
            for child in &body.statements {
                walk_stmt_tree_with_recursion(visitor, child);
            }
        }
        StatementKind::Synchronized { body, .. } => {
            for child in &body.statements {
                walk_stmt_tree_with_recursion(visitor, child);
            }
        }
        StatementKind::Defer(deferred) => {
            walk_stmt_tree_with_recursion(visitor, deferred);
        }
        StatementKind::Block(inner) | StatementKind::Unsafe(inner) => {
            for child in &inner.statements {
                walk_stmt_tree_with_recursion(visitor, child);
            }
        }
        // Leaf nodes: do nothing
        StatementKind::VariableDecl(_)
        | StatementKind::Destructure(_)
        | StatementKind::Expression(_)
        | StatementKind::Return(_)
        | StatementKind::Free(_)
        | StatementKind::Throw(_)
        | StatementKind::Break
        | StatementKind::Continue
        | StatementKind::Declaration(_)
        | StatementKind::SuperCall { .. } => {}
    }
}

/// Dispatch statement to appropriate visitor method (leaf nodes only).
/// This DOES NOT automatically traverse child blocks.
/// Use walk_stmt_tree_with_recursion() for automatic traversal.
/// Exhaustive over all StatementKind variants.
pub fn walk_stmt_tree(visitor: &mut dyn StatementVisitor, stmt: &Statement) {
    match &stmt.kind {
        StatementKind::VariableDecl(var) => {
            visitor.visit_variable_decl(var);
        }
        StatementKind::Destructure(d) => {
            visitor.visit_destructure(d);
        }
        StatementKind::Expression(expr) => {
            visitor.visit_expression_stmt(expr);
        }
        StatementKind::Return(Some(expr)) => {
            visitor.visit_return_some(expr);
        }
        StatementKind::Return(None) => {
            visitor.visit_return_none();
        }
        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => {
            visitor.visit_if(condition, then_block, else_block, else_if);
        }
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
            vectorize_hint: _,
        } => {
            visitor.visit_for_loop(init, condition, update, body);
        }
        StatementKind::ForOf {
            pattern,
            iterable,
            body,
            vectorize_hint: _,
        } => {
            visitor.visit_for_of(pattern, iterable, body);
        }
        StatementKind::While {
            condition,
            body,
            vectorize_hint: _,
        } => {
            visitor.visit_while(condition, body);
        }
        StatementKind::DoWhile {
            body,
            condition,
            vectorize_hint: _,
        } => {
            visitor.visit_do_while(body, condition);
        }
        StatementKind::Defer(deferred) => {
            visitor.visit_defer(deferred);
        }
        StatementKind::Free(expr) => {
            visitor.visit_free(expr);
        }
        StatementKind::Throw(expr) => {
            visitor.visit_throw(expr);
        }
        StatementKind::TryCatch {
            try_block,
            catches,
            finally_block,
        } => {
            visitor.visit_try_catch(try_block, catches, finally_block);
        }
        StatementKind::TryResources { resources, body } => {
            visitor.visit_try_resources(resources, body);
        }
        StatementKind::Synchronized { lock, body } => {
            visitor.visit_synchronized(lock, body);
        }
        StatementKind::Declaration(decl) => {
            visitor.visit_declaration(decl);
        }
        StatementKind::SuperCall { args } => {
            visitor.visit_super_call(args);
        }
        StatementKind::Block(block) => {
            visitor.visit_block(block);
        }
        StatementKind::Unsafe(block) => {
            visitor.visit_unsafe(block);
        }
        StatementKind::Break => {
            visitor.visit_break();
        }
        StatementKind::Continue => {
            visitor.visit_continue();
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;
    use axle_diagnostics::Span;

    use super::*;
    use crate::declaration::Mutability;
    use crate::expression::{Expression, ExpressionKind};
    use crate::pattern::ForPattern;
    use crate::types::AxleType;

    /// Records one tag per `visit_*` call, in call order. Each tag embeds
    /// enough of the visited node's own data (an int literal value, a
    /// variable name, a child count) that two different trees never
    /// produce the same event sequence — a walk that skips a child, visits
    /// the wrong one, or visits out of order changes the recorded vector.
    #[derive(Default)]
    struct RecordingVisitor {
        events: Vec<String>,
    }

    fn int_tag(expr: &Expression) -> String {
        match &expr.kind {
            ExpressionKind::IntLiteral(n) => n.to_string(),
            ExpressionKind::Identifier(s) => s.clone(),
            _ => "?".to_string(),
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

    impl StatementVisitor for RecordingVisitor {
        fn visit_variable_decl(&mut self, var: &VariableDecl) {
            self.events.push(format!("var:{}", var.name));
        }
        fn visit_expression_stmt(&mut self, expr: &crate::Expression) {
            self.events.push(format!("exprstmt:{}", int_tag(expr)));
        }
        fn visit_return_some(&mut self, expr: &crate::Expression) {
            self.events.push(format!("return_some:{}", int_tag(expr)));
        }
        fn visit_return_none(&mut self) {
            self.events.push("return_none".to_string());
        }
        fn visit_if(
            &mut self,
            condition: &crate::Expression,
            _then_block: &Block,
            _else_block: &Option<Block>,
            _else_if: &Option<Box<Statement>>,
        ) {
            self.events.push(format!("if:{}", int_tag(condition)));
        }
        fn visit_for_loop(
            &mut self,
            _init: &Option<Box<Statement>>,
            condition: &Option<crate::Expression>,
            _update: &Option<crate::Expression>,
            _body: &Block,
        ) {
            let tag = condition.as_ref().map(int_tag).unwrap_or_default();
            self.events.push(format!("for:{}", tag));
        }
        fn visit_for_of(
            &mut self,
            _pattern: &ForPattern,
            iterable: &crate::Expression,
            _body: &Block,
        ) {
            self.events.push(format!("forof:{}", int_tag(iterable)));
        }
        fn visit_while(&mut self, condition: &crate::Expression, _body: &Block) {
            self.events.push(format!("while:{}", int_tag(condition)));
        }
        fn visit_do_while(&mut self, _body: &Block, condition: &crate::Expression) {
            self.events.push(format!("dowhile:{}", int_tag(condition)));
        }
        fn visit_defer(&mut self, _deferred: &Statement) {
            self.events.push("defer".to_string());
        }
        fn visit_free(&mut self, expr: &crate::Expression) {
            self.events.push(format!("free:{}", int_tag(expr)));
        }
        fn visit_throw(&mut self, expr: &crate::Expression) {
            self.events.push(format!("throw:{}", int_tag(expr)));
        }
        fn visit_try_catch(
            &mut self,
            _try_block: &Block,
            catches: &[CatchClause],
            _finally_block: &Option<Block>,
        ) {
            self.events.push(format!("trycatch:{}", catches.len()));
        }
        fn visit_try_resources(&mut self, resources: &[ResourceDecl], _body: &Block) {
            self.events
                .push(format!("tryresources:{}", resources.len()));
        }
        fn visit_synchronized(&mut self, lock: &Option<Box<crate::Expression>>, _body: &Block) {
            let tag = lock.as_deref().map(int_tag).unwrap_or_default();
            self.events.push(format!("sync:{}", tag));
        }
        fn visit_declaration(&mut self, _decl: &crate::Declaration) {
            self.events.push("declaration".to_string());
        }
        fn visit_super_call(&mut self, args: &[crate::Expression]) {
            self.events.push(format!("supercall:{}", args.len()));
        }
        fn visit_block(&mut self, block: &Block) {
            self.events
                .push(format!("block:{}", block.statements.len()));
        }
        fn visit_unsafe(&mut self, block: &Block) {
            self.events
                .push(format!("unsafe:{}", block.statements.len()));
        }
        fn visit_break(&mut self) {
            self.events.push("break".to_string());
        }
        fn visit_continue(&mut self) {
            self.events.push("continue".to_string());
        }
    }

    #[test]
    fn test_walk_stmt_tree_if_dispatches_without_descending() {
        let then_block = Block::new(vec![stmt_expr(1)], Span::new(0, 1));
        let if_stmt = Statement::new(
            StatementKind::If {
                condition: expr_int(0),
                then_block,
                else_block: Some(Block::new(vec![stmt_expr(2)], Span::new(0, 1))),
                else_if: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree(&mut v, &if_stmt);
        // Leaf-only dispatch: only the compound node itself is visited,
        // never its then/else children.
        assert_eq!(v.events, vec!["if:0".to_string()]);
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_if_visits_condition_then_and_else_in_order() {
        let then_block = Block::new(vec![stmt_expr(1)], Span::new(0, 1));
        let else_block = Block::new(vec![stmt_expr(2)], Span::new(0, 1));
        let if_stmt = Statement::new(
            StatementKind::If {
                condition: expr_int(0),
                then_block,
                else_block: Some(else_block),
                else_if: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &if_stmt);
        assert_eq!(
            v.events,
            vec![
                "if:0".to_string(),
                "exprstmt:1".to_string(),
                "exprstmt:2".to_string()
            ]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_if_without_else_skips_else_branch() {
        let then_block = Block::new(vec![stmt_expr(1)], Span::new(0, 1));
        let if_stmt = Statement::new(
            StatementKind::If {
                condition: expr_int(0),
                then_block,
                else_block: None,
                else_if: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &if_stmt);
        assert_eq!(v.events, vec!["if:0".to_string(), "exprstmt:1".to_string()]);
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_else_if_chain_descends_recursively() {
        let inner_if = Statement::new(
            StatementKind::If {
                condition: expr_int(2),
                then_block: Block::new(vec![stmt_expr(3)], Span::new(0, 1)),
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
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &outer_if);
        assert_eq!(
            v.events,
            vec![
                "if:0".to_string(),
                "exprstmt:1".to_string(),
                "if:2".to_string(),
                "exprstmt:3".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_for_loop_only_recurses_into_body() {
        // `init` is handed to `visit_for_loop` as a plain reference — the
        // recursion contract only auto-descends into `body`.
        let init_var = VariableDecl {
            name: "i".to_string(),
            var_type: None,
            initializer: None,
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
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &for_stmt);
        assert_eq!(
            v.events,
            vec!["for:9".to_string(), "exprstmt:7".to_string()]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_for_of_visits_iterable_and_body() {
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
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &for_of);
        assert_eq!(
            v.events,
            vec!["forof:5".to_string(), "exprstmt:6".to_string()]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_while_visits_condition_and_body() {
        let while_stmt = Statement::new(
            StatementKind::While {
                condition: expr_int(4),
                body: Block::new(vec![stmt_expr(6)], Span::new(0, 1)),
                vectorize_hint: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &while_stmt);
        assert_eq!(
            v.events,
            vec!["while:4".to_string(), "exprstmt:6".to_string()]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_do_while_visits_body_and_condition() {
        let do_while = Statement::new(
            StatementKind::DoWhile {
                body: Block::new(vec![stmt_expr(6)], Span::new(0, 1)),
                condition: expr_int(4),
                vectorize_hint: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &do_while);
        assert_eq!(
            v.events,
            vec!["dowhile:4".to_string(), "exprstmt:6".to_string()]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_defer_descends_into_deferred_statement() {
        let defer_stmt = Statement::new(
            StatementKind::Defer(Box::new(stmt_expr(40))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &defer_stmt);
        assert_eq!(
            v.events,
            vec!["defer".to_string(), "exprstmt:40".to_string()]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_try_catch_visits_try_every_catch_and_finally_in_order() {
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
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &try_stmt);
        assert_eq!(
            v.events,
            vec![
                "trycatch:2".to_string(),
                "exprstmt:10".to_string(),
                "exprstmt:11".to_string(),
                "exprstmt:12".to_string(),
                "exprstmt:13".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_try_catch_without_catches_or_finally_visits_try_only() {
        let try_stmt = Statement::new(
            StatementKind::TryCatch {
                try_block: Block::new(vec![stmt_expr(10)], Span::new(0, 1)),
                catches: vec![],
                finally_block: None,
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &try_stmt);
        assert_eq!(
            v.events,
            vec!["trycatch:0".to_string(), "exprstmt:10".to_string()]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_try_resources_visits_body() {
        let resource = ResourceDecl {
            name: "r".to_string(),
            resource_type: AxleType::I32,
            initializer: expr_int(30),
            span: Span::new(0, 1),
        };
        let try_res = Statement::new(
            StatementKind::TryResources {
                resources: vec![resource],
                body: Block::new(vec![stmt_expr(31)], Span::new(0, 1)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &try_res);
        assert_eq!(
            v.events,
            vec!["tryresources:1".to_string(), "exprstmt:31".to_string()]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_synchronized_visits_lock_and_body() {
        let sync_stmt = Statement::new(
            StatementKind::Synchronized {
                lock: Some(Box::new(expr_int(20))),
                body: Block::new(vec![stmt_expr(21)], Span::new(0, 1)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &sync_stmt);
        assert_eq!(
            v.events,
            vec!["sync:20".to_string(), "exprstmt:21".to_string()]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_synchronized_without_lock_visits_body_only() {
        let sync_stmt = Statement::new(
            StatementKind::Synchronized {
                lock: None,
                body: Block::new(vec![stmt_expr(21)], Span::new(0, 1)),
            },
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &sync_stmt);
        assert_eq!(
            v.events,
            vec!["sync:".to_string(), "exprstmt:21".to_string()]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_block_and_unsafe_descend_into_inner_statements() {
        let block_stmt = Statement::new(
            StatementKind::Block(Box::new(Block::new(vec![stmt_expr(50)], Span::new(0, 1)))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let unsafe_stmt = Statement::new(
            StatementKind::Unsafe(Box::new(Block::new(vec![stmt_expr(51)], Span::new(0, 1)))),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(&mut v, &block_stmt);
        walk_stmt_tree_with_recursion(&mut v, &unsafe_stmt);
        assert_eq!(
            v.events,
            vec![
                "block:1".to_string(),
                "exprstmt:50".to_string(),
                "unsafe:1".to_string(),
                "exprstmt:51".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_stmt_tree_with_recursion_leaf_kinds_produce_a_single_event() {
        let mut v = RecordingVisitor::default();
        walk_stmt_tree_with_recursion(
            &mut v,
            &Statement::new(StatementKind::Break, Span::new(0, 1), NodeId::new(0)),
        );
        walk_stmt_tree_with_recursion(
            &mut v,
            &Statement::new(StatementKind::Continue, Span::new(0, 1), NodeId::new(0)),
        );
        walk_stmt_tree_with_recursion(
            &mut v,
            &Statement::new(StatementKind::Return(None), Span::new(0, 1), NodeId::new(0)),
        );
        walk_stmt_tree_with_recursion(
            &mut v,
            &Statement::new(
                StatementKind::SuperCall {
                    args: vec![expr_int(1), expr_int(2)],
                },
                Span::new(0, 1),
                NodeId::new(0),
            ),
        );
        assert_eq!(
            v.events,
            vec![
                "break".to_string(),
                "continue".to_string(),
                "return_none".to_string(),
                "supercall:2".to_string(),
            ]
        );
    }
}

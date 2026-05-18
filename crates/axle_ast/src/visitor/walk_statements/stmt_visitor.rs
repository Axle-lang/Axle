//! Focused statement-only visitor surface.
//!
//! `StatementVisitor` is simpler than `AstVisitor` for analyses that
//! only care about statement shape (no expression / type recursion).
//! Pair with [`walk_stmt_tree_with_recursion`] when child-block
//! traversal must happen automatically.

use crate::statement::{Block, CatchClause, ResourceDecl, Statement, StatementKind, SwitchCase};

/// Trait for traversing statements without modifying them.
/// Simpler than `AstVisitor` for focused statement-only analysis.
///
/// # Default Behavior
/// The default method implementations do NOT recurse into child blocks.
/// Use `walk_stmt_tree_with_recursion()` to dispatch AND automatically traverse children.
/// If you override a container method (If, While, Switch, etc.), use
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
    fn visit_variable_decl(&mut self, _var: &crate::declaration::VariableDecl) {}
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
        _pattern: &crate::pattern::ForPattern,
        _iterable: &crate::Expression,
        _body: &Block,
    ) {
    }
    fn visit_for_in(
        &mut self,
        _pattern: &crate::pattern::ForPattern,
        _iterable: &crate::Expression,
        _body: &Block,
    ) {
    }
    fn visit_while(&mut self, _condition: &crate::Expression, _body: &Block) {}
    fn visit_do_while(&mut self, _body: &Block, _condition: &crate::Expression) {}
    fn visit_switch(
        &mut self,
        _value: &crate::Expression,
        _cases: &[SwitchCase],
        _default: &Option<Block>,
    ) {
    }
    fn visit_defer(&mut self, _deferred: &Statement) {}
    fn visit_free(&mut self, _expr: &crate::Expression) {}
    fn visit_throw(&mut self, _expr: &crate::Expression) {}
    fn visit_try_catch(&mut self, _try_block: &Block, _catches: &[CatchClause]) {}
    fn visit_try_resources(&mut self, _resources: &[ResourceDecl], _body: &Block) {}
    fn visit_synchronized(&mut self, _lock: &Option<Box<crate::Expression>>, _body: &Block) {}
    fn visit_declaration(&mut self, _decl: &crate::Declaration) {}
    fn visit_super_call(&mut self, _args: &[crate::Expression]) {}
    fn visit_block(&mut self, _block: &Block) {}
    fn visit_break(&mut self) {}
    fn visit_continue(&mut self) {}
    fn visit_unset(&mut self, _var_name: &str) {}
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
        | StatementKind::ForIn { body, .. }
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
        StatementKind::Switch { cases, default, .. } => {
            for case in cases {
                for child in &case.body.statements {
                    walk_stmt_tree_with_recursion(visitor, child);
                }
            }
            if let Some(def) = default {
                for child in &def.statements {
                    walk_stmt_tree_with_recursion(visitor, child);
                }
            }
        }
        StatementKind::TryCatch { try_block, catches } => {
            for child in &try_block.statements {
                walk_stmt_tree_with_recursion(visitor, child);
            }
            for catch in catches {
                for child in &catch.body.statements {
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
        StatementKind::Block(inner) => {
            for child in &inner.statements {
                walk_stmt_tree_with_recursion(visitor, child);
            }
        }
        // Leaf nodes: do nothing
        StatementKind::VariableDecl(_)
        | StatementKind::Expression(_)
        | StatementKind::Return(_)
        | StatementKind::Free(_)
        | StatementKind::Throw(_)
        | StatementKind::Break
        | StatementKind::Continue
        | StatementKind::Unset(_)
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
        StatementKind::ForIn {
            pattern,
            iterable,
            body,
            vectorize_hint: _,
        } => {
            visitor.visit_for_in(pattern, iterable, body);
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
        StatementKind::Switch {
            value,
            cases,
            default,
        } => {
            visitor.visit_switch(value, cases, default);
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
        StatementKind::TryCatch { try_block, catches } => {
            visitor.visit_try_catch(try_block, catches);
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
        StatementKind::Break => {
            visitor.visit_break();
        }
        StatementKind::Continue => {
            visitor.visit_continue();
        }
        StatementKind::Unset(var_name) => {
            visitor.visit_unset(var_name);
        }
    }
}

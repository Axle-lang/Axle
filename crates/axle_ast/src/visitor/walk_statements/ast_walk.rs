//! Full AST recursion for statements / blocks / patterns against
//! [`super::super::AstVisitor`].

use crate::pattern::Pattern;
use crate::statement::{Block, Statement, StatementKind};

use super::super::{walk_declaration, walk_expression, walk_type, AstVisitor};

pub fn walk_block(visitor: &mut dyn AstVisitor, block: &Block) {
    visitor.visit_block(block);
    for stmt in &block.statements {
        walk_statement(visitor, stmt);
    }
}

pub fn walk_statement(visitor: &mut dyn AstVisitor, stmt: &Statement) {
    visitor.visit_statement(stmt);
    match &stmt.kind {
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
        StatementKind::ForIn { iterable, body, .. } => {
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
        StatementKind::Switch {
            value,
            cases,
            default,
        } => {
            walk_expression(visitor, value);
            for case in cases {
                walk_expression(visitor, &case.value);
                walk_block(visitor, &case.body);
            }
            if let Some(default_block) = default {
                walk_block(visitor, default_block);
            }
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
        StatementKind::TryCatch { try_block, catches } => {
            walk_block(visitor, try_block);
            for catch in catches {
                walk_block(visitor, &catch.body);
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
        StatementKind::Return(None) => {}
        StatementKind::Break => {}
        StatementKind::Continue => {}
        StatementKind::Unset(_) => {}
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

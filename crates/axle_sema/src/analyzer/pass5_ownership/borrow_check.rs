//! Borrow check for `mut<T>` parameters.
//!
//! A `mut<T>` qualifier declares that the callee intends to mutate the
//! caller's value (exclusive mutable borrow). When a function parameter
//! carries that qualifier but the body never actually mutates it, the
//! qualifier is misleading and probably a typo. This pass emits E0001
//! for each such parameter — non-fatal, the analyzer keeps going.
//!
//! The check is conservative: we look for any top-level assignment
//! whose target is the parameter name. Indirect mutations (pointer
//! stores, deep field writes through aliases) are ignored for now.

use crate::SemanticResult;
use axle_ast::{
    Block, DeclarationKind, Expression, ExpressionKind, OwnershipKind, Program, Statement,
    StatementKind,
};
use std::collections::HashSet;

impl crate::Analyzer {
    /// Walk every function and warn for `mut<T>` parameters that are
    /// never mutated in the body.
    pub(crate) fn check_mut_params(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                check_function(func, &mut self.errors);
            }
        }
        Ok(())
    }
}

fn check_function(func: &axle_ast::FunctionDecl, errors: &mut Vec<crate::SemanticError>) {
    let muts: Vec<(String, axle_ast::Span)> = func
        .params
        .iter()
        .filter(|p| p.ownership == OwnershipKind::Mutable)
        .map(|p| (p.name.clone(), p.span))
        .collect();
    if muts.is_empty() {
        return;
    }

    let mut mutated: HashSet<String> = HashSet::new();
    scan_block(&func.body, &mut mutated);

    for (name, span) in muts {
        if !mutated.contains(&name) {
            errors.push(crate::SemanticError::new(
                crate::error::ErrorCode::E0281,
                format!(
                    "mut<> parameter '{name}' is never mutated; drop the 'mut<>' qualifier",
                    name = name
                ),
                span,
            ));
        }
    }
}

fn scan_block(block: &Block, mutated: &mut HashSet<String>) {
    for stmt in &block.statements {
        scan_stmt(stmt, mutated);
    }
}

fn scan_stmt(stmt: &Statement, mutated: &mut HashSet<String>) {
    match &stmt.kind {
        StatementKind::VariableDecl(v) => {
            if let Some(init) = &v.initializer {
                scan_expr(init, mutated);
            }
        }
        StatementKind::Expression(e)
        | StatementKind::Throw(e)
        | StatementKind::Free(e) => scan_expr(e, mutated),
        StatementKind::Return(Some(e)) => scan_expr(e, mutated),
        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => {
            scan_expr(condition, mutated);
            scan_block(then_block, mutated);
            if let Some(b) = else_block {
                scan_block(b, mutated);
            }
            if let Some(ei) = else_if {
                scan_stmt(ei, mutated);
            }
        }
        StatementKind::While { condition, body } => {
            scan_expr(condition, mutated);
            scan_block(body, mutated);
        }
        StatementKind::DoWhile { body, condition } => {
            scan_block(body, mutated);
            scan_expr(condition, mutated);
        }
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
        } => {
            if let Some(s) = init {
                scan_stmt(s, mutated);
            }
            if let Some(c) = condition {
                scan_expr(c, mutated);
            }
            if let Some(u) = update {
                scan_expr(u, mutated);
            }
            scan_block(body, mutated);
        }
        StatementKind::ForOf { iterable, body, .. }
        | StatementKind::ForIn { iterable, body, .. } => {
            scan_expr(iterable, mutated);
            scan_block(body, mutated);
        }
        StatementKind::Block(b) => scan_block(b, mutated),
        StatementKind::Switch {
            value,
            cases,
            default,
        } => {
            scan_expr(value, mutated);
            for case in cases {
                scan_block(&case.body, mutated);
            }
            if let Some(d) = default {
                scan_block(d, mutated);
            }
        }
        StatementKind::Defer(inner) => scan_stmt(inner, mutated),
        StatementKind::SuperCall { args } => {
            for a in args {
                scan_expr(a, mutated);
            }
        }
        _ => {}
    }
}

fn scan_expr(expr: &Expression, mutated: &mut HashSet<String>) {
    match &expr.kind {
        ExpressionKind::Assignment { target, value }
        | ExpressionKind::CompoundAssignment { target, value, .. } => {
            if let ExpressionKind::Identifier(n) = &target.kind {
                mutated.insert(n.clone());
            }
            scan_expr(target, mutated);
            scan_expr(value, mutated);
        }
        ExpressionKind::PreIncrement(inner)
        | ExpressionKind::PreDecrement(inner)
        | ExpressionKind::PostIncrement(inner)
        | ExpressionKind::PostDecrement(inner) => {
            if let ExpressionKind::Identifier(n) = &inner.kind {
                mutated.insert(n.clone());
            }
            scan_expr(inner, mutated);
        }
        ExpressionKind::Binary { left, right, .. } => {
            scan_expr(left, mutated);
            scan_expr(right, mutated);
        }
        ExpressionKind::Unary { operand, .. } => scan_expr(operand, mutated),
        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            scan_expr(condition, mutated);
            scan_expr(then_expr, mutated);
            scan_expr(else_expr, mutated);
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            scan_expr(callee, mutated);
            for a in args {
                scan_expr(a, mutated);
            }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            scan_expr(object, mutated);
            for a in args {
                scan_expr(a, mutated);
            }
        }
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => scan_expr(object, mutated),
        ExpressionKind::IndexAccess { object, index } => {
            scan_expr(object, mutated);
            scan_expr(index, mutated);
        }
        ExpressionKind::Cast { expr: inner, .. }
        | ExpressionKind::TypeCheck { expr: inner, .. }
        | ExpressionKind::TypeCheckNot { expr: inner, .. } => scan_expr(inner, mutated),
        ExpressionKind::ArrayInit(elems) => {
            for e in elems {
                scan_expr(e, mutated);
            }
        }
        ExpressionKind::Match { value, arms } => {
            scan_expr(value, mutated);
            for arm in arms {
                scan_expr(&arm.body, mutated);
            }
        }
        ExpressionKind::New { args, .. } | ExpressionKind::ArenaAllocate { args, .. } => {
            for a in args {
                scan_expr(a, mutated);
            }
        }
        _ => {}
    }
}

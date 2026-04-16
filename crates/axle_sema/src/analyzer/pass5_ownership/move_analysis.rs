//! Move analysis for `own<T>` parameters.
//!
//! When a parameter is declared `own<T>`, ownership is transferred into
//! the function and the value may not be used more than once. This pass
//! walks every function body counting identifier references that resolve
//! to an `own<T>` parameter and emits E0280 when the count exceeds one.
//!
//! Zero usages are not an error here — sometimes ownership is consumed
//! via a destructor/drop path — so we do not emit a warning for that.
//! This is a conservative-but-safe MVP; richer CFG-based analysis lives
//! in later sub-passes (escape analysis, drop-site insertion).

use crate::SemanticResult;
use axle_ast::{
    AxleType, Block, DeclarationKind, Expression, ExpressionKind, OwnershipKind,
    Program, Statement, StatementKind,
};
use std::collections::HashMap;

impl crate::Analyzer {
    /// Scan every function body for multi-use of `own<T>` parameters.
    pub(crate) fn check_owned_params(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                check_function(func, &mut self.errors);
            }
        }
        Ok(())
    }
}

fn check_function(func: &axle_ast::FunctionDecl, errors: &mut Vec<crate::SemanticError>) {
    // Gather owned parameters only — avoid walking the body if the function
    // has none.
    let owned: Vec<(String, axle_ast::Span)> = func
        .params
        .iter()
        .filter(|p| p.ownership == OwnershipKind::Owned)
        .map(|p| (p.name.clone(), p.span))
        .collect();
    if owned.is_empty() {
        return;
    }

    let mut counts: HashMap<String, usize> = HashMap::new();
    count_in_block(&func.body, &mut counts);

    for (name, param_span) in owned {
        let uses = counts.get(&name).copied().unwrap_or(0);
        if uses > 1 {
            errors.push(crate::SemanticError::new(
                crate::error::ErrorCode::E0001,
                format!(
                    "own<{name}> parameter '{name}' used {uses} times; \
                     ownership may only be consumed once",
                    name = name,
                    uses = uses
                ),
                param_span,
            ));
        }
    }

    // Suppress the unused_variables warning on AxleType now that we touch
    // the ownership kind only at the parameter level.
    let _ = AxleType::Void;
}

fn count_in_block(block: &Block, counts: &mut HashMap<String, usize>) {
    for stmt in &block.statements {
        count_in_stmt(stmt, counts);
    }
}

fn count_in_stmt(stmt: &Statement, counts: &mut HashMap<String, usize>) {
    match &stmt.kind {
        StatementKind::VariableDecl(v) => {
            if let Some(init) = &v.initializer {
                count_in_expr(init, counts);
            }
        }
        StatementKind::Expression(e) => count_in_expr(e, counts),
        StatementKind::Return(Some(e)) => count_in_expr(e, counts),
        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => {
            count_in_expr(condition, counts);
            count_in_block(then_block, counts);
            if let Some(b) = else_block {
                count_in_block(b, counts);
            }
            if let Some(ei) = else_if {
                count_in_stmt(ei, counts);
            }
        }
        StatementKind::While { condition, body } => {
            count_in_expr(condition, counts);
            count_in_block(body, counts);
        }
        StatementKind::DoWhile { body, condition } => {
            count_in_block(body, counts);
            count_in_expr(condition, counts);
        }
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
        } => {
            if let Some(s) = init {
                count_in_stmt(s, counts);
            }
            if let Some(c) = condition {
                count_in_expr(c, counts);
            }
            if let Some(u) = update {
                count_in_expr(u, counts);
            }
            count_in_block(body, counts);
        }
        StatementKind::ForOf { iterable, body, .. }
        | StatementKind::ForIn { iterable, body, .. } => {
            count_in_expr(iterable, counts);
            count_in_block(body, counts);
        }
        StatementKind::Block(b) => count_in_block(b, counts),
        StatementKind::Switch {
            value,
            cases,
            default,
        } => {
            count_in_expr(value, counts);
            for case in cases {
                count_in_block(&case.body, counts);
            }
            if let Some(d) = default {
                count_in_block(d, counts);
            }
        }
        StatementKind::Throw(e) | StatementKind::Free(e) => count_in_expr(e, counts),
        StatementKind::SuperCall { args } => {
            for a in args {
                count_in_expr(a, counts);
            }
        }
        StatementKind::Defer(inner) => count_in_stmt(inner, counts),
        _ => {}
    }
}

fn count_in_expr(expr: &Expression, counts: &mut HashMap<String, usize>) {
    match &expr.kind {
        ExpressionKind::Identifier(name) => {
            *counts.entry(name.clone()).or_insert(0) += 1;
        }
        ExpressionKind::Binary { left, right, .. } => {
            count_in_expr(left, counts);
            count_in_expr(right, counts);
        }
        ExpressionKind::Unary { operand, .. } => count_in_expr(operand, counts),
        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            count_in_expr(condition, counts);
            count_in_expr(then_expr, counts);
            count_in_expr(else_expr, counts);
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            count_in_expr(callee, counts);
            for a in args {
                count_in_expr(a, counts);
            }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            count_in_expr(object, counts);
            for a in args {
                count_in_expr(a, counts);
            }
        }
        ExpressionKind::Assignment { target, value } => {
            count_in_expr(target, counts);
            count_in_expr(value, counts);
        }
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => count_in_expr(object, counts),
        ExpressionKind::IndexAccess { object, index } => {
            count_in_expr(object, counts);
            count_in_expr(index, counts);
        }
        ExpressionKind::Cast { expr: inner, .. }
        | ExpressionKind::TypeCheck { expr: inner, .. }
        | ExpressionKind::TypeCheckNot { expr: inner, .. } => count_in_expr(inner, counts),
        ExpressionKind::ArrayInit(elems) => {
            for e in elems {
                count_in_expr(e, counts);
            }
        }
        ExpressionKind::Match { value, arms } => {
            count_in_expr(value, counts);
            for arm in arms {
                count_in_expr(&arm.body, counts);
            }
        }
        ExpressionKind::New { args, .. } | ExpressionKind::ArenaAllocate { args, .. } => {
            for a in args {
                count_in_expr(a, counts);
            }
        }
        _ => {}
    }
}

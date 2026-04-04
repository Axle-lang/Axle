//! Shared utilities for walking expression trees.

use axle_ast::{Expression, ExpressionKind};

/// Extract all variable names referenced in an expression.
pub fn extract_variable_refs(expr: &Expression) -> Vec<String> {
    match &expr.kind {
        ExpressionKind::Identifier(name) => vec![name.clone()],

        ExpressionKind::Binary { left, right, .. } => {
            let mut vars = extract_variable_refs(left);
            vars.extend(extract_variable_refs(right));
            vars
        }

        ExpressionKind::Unary { operand, .. } => extract_variable_refs(operand),

        ExpressionKind::FunctionCall { callee, args, .. } => {
            let mut vars = extract_variable_refs(callee);
            for arg in args {
                vars.extend(extract_variable_refs(arg));
            }
            vars
        }

        ExpressionKind::FieldAccess { object, .. } => extract_variable_refs(object),

        ExpressionKind::IndexAccess { object, index } => {
            let mut vars = extract_variable_refs(object);
            vars.extend(extract_variable_refs(index));
            vars
        }

        ExpressionKind::Dereference(operand) => extract_variable_refs(operand),

        ExpressionKind::AddressOf(operand) => extract_variable_refs(operand),

        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            let mut vars = extract_variable_refs(condition);
            vars.extend(extract_variable_refs(then_expr));
            vars.extend(extract_variable_refs(else_expr));
            vars
        }

        ExpressionKind::Assignment { target, value } => {
            let mut vars = extract_variable_refs(target);
            vars.extend(extract_variable_refs(value));
            vars
        }

        ExpressionKind::ArrayInit(exprs) => {
            let mut vars = Vec::new();
            for e in exprs {
                vars.extend(extract_variable_refs(e));
            }
            vars
        }

        ExpressionKind::StructInit { fields, .. } => {
            let mut vars = Vec::new();
            for field in fields {
                vars.extend(extract_variable_refs(&field.value));
            }
            vars
        }

        _ => Vec::new(),
    }
}

/// Check if a variable is referenced in an expression.
pub fn variable_referenced_in_expr(expr: &Expression, var_name: &str) -> bool {
    match &expr.kind {
        ExpressionKind::Identifier(name) => name == var_name,

        ExpressionKind::Binary { left, right, .. } => {
            variable_referenced_in_expr(left, var_name)
                || variable_referenced_in_expr(right, var_name)
        }

        ExpressionKind::Unary { operand, .. } => variable_referenced_in_expr(operand, var_name),

        ExpressionKind::FunctionCall { callee, args, .. } => {
            variable_referenced_in_expr(callee, var_name)
                || args
                    .iter()
                    .any(|arg| variable_referenced_in_expr(arg, var_name))
        }

        ExpressionKind::FieldAccess { object, .. } => variable_referenced_in_expr(object, var_name),

        ExpressionKind::IndexAccess { object, index } => {
            variable_referenced_in_expr(object, var_name)
                || variable_referenced_in_expr(index, var_name)
        }

        ExpressionKind::Dereference(operand) => variable_referenced_in_expr(operand, var_name),

        ExpressionKind::AddressOf(operand) => variable_referenced_in_expr(operand, var_name),

        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            variable_referenced_in_expr(condition, var_name)
                || variable_referenced_in_expr(then_expr, var_name)
                || variable_referenced_in_expr(else_expr, var_name)
        }

        ExpressionKind::Assignment { target, value } => {
            variable_referenced_in_expr(target, var_name)
                || variable_referenced_in_expr(value, var_name)
        }

        ExpressionKind::ArrayInit(exprs) => {
            exprs.iter().any(|e| variable_referenced_in_expr(e, var_name))
        }

        ExpressionKind::StructInit { fields, .. } => {
            fields
                .iter()
                .any(|field| variable_referenced_in_expr(&field.value, var_name))
        }

        _ => false,
    }
}

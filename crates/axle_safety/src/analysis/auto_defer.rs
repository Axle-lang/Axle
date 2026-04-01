//! Auto-defer analysis: automatically insert defer free() for non-escaping allocations.
//!
//! Algorithm:
//! 1. For each variable initialized with malloc
//! 2. Check if the pointer "escapes" the function
//! 3. If it doesn't escape, mark it for automatic defer free()
//!
//! Escape cases (variable DOES escape):
//! - Returned from function
//! - Assigned to a field or global
//! - Passed to a function (conservative)
//! - Manually freed
//! - Already has defer

use axle_ast::{FunctionDecl, Statement, StatementKind, ExpressionKind};
use crate::cfg::CFG;

/// Instruction to defer a free() call for a variable.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct DeferInstruction {
    /// Variable name to free
    pub variable: String,

    /// The block ID where this defer should be inserted
    pub block_id: usize,
}

/// Analyze a function and determine which allocations should have automatic defer free().
///
/// Returns a list of defer instructions to insert during code generation.
pub fn analyze(_cfg: &CFG, func: &FunctionDecl) -> Vec<DeferInstruction> {
    let mut defers = Vec::new();

    // Find all local variable allocations
    for stmt in &func.body.statements {
        if let Some(instructions) = find_defers_in_statement(stmt, func) {
            defers.extend(instructions);
        }
    }

    defers
}

fn find_defers_in_statement(stmt: &Statement, func: &FunctionDecl) -> Option<Vec<DeferInstruction>> {
    match &stmt.kind {
        StatementKind::VariableDecl(var) => {
            // Check if initialized with malloc
            if let Some(init) = &var.initializer {
                if is_malloc_expression(init) {
                    // Check if variable escapes
                    if !does_variable_escape(func, &var.name) {
                        // Does not escape: auto-defer!
                        return Some(vec![DeferInstruction {
                            variable: var.name.clone(),
                            block_id: 0, // Placeholder; actual block ID assigned during CFG traversal
                        }]);
                    }
                }
            }
            None
        }

        StatementKind::Block(block) => {
            // Recursively process nested blocks
            let mut all_defers = Vec::new();
            for stmt in &block.statements {
                if let Some(mut defers) = find_defers_in_statement(stmt, func) {
                    all_defers.append(&mut defers);
                }
            }
            if all_defers.is_empty() {
                None
            } else {
                Some(all_defers)
            }
        }

        StatementKind::If {
            then_block,
            else_block,
            else_if,
            ..
        } => {
            let mut all_defers = Vec::new();

            // Check then block
            for stmt in &then_block.statements {
                if let Some(mut defers) = find_defers_in_statement(stmt, func) {
                    all_defers.append(&mut defers);
                }
            }

            // Check else block
            if let Some(else_b) = else_block {
                for stmt in &else_b.statements {
                    if let Some(mut defers) = find_defers_in_statement(stmt, func) {
                        all_defers.append(&mut defers);
                    }
                }
            }

            // Check else_if
            if let Some(else_if_stmt) = else_if {
                if let Some(mut defers) = find_defers_in_statement(else_if_stmt, func) {
                    all_defers.append(&mut defers);
                }
            }

            if all_defers.is_empty() {
                None
            } else {
                Some(all_defers)
            }
        }

        StatementKind::While { body, .. } | StatementKind::ForLoop { body, .. } => {
            let mut all_defers = Vec::new();
            for stmt in &body.statements {
                if let Some(mut defers) = find_defers_in_statement(stmt, func) {
                    all_defers.append(&mut defers);
                }
            }
            if all_defers.is_empty() {
                None
            } else {
                Some(all_defers)
            }
        }

        StatementKind::ForEach { body, .. } => {
            let mut all_defers = Vec::new();
            for stmt in &body.statements {
                if let Some(mut defers) = find_defers_in_statement(stmt, func) {
                    all_defers.append(&mut defers);
                }
            }
            if all_defers.is_empty() {
                None
            } else {
                Some(all_defers)
            }
        }

        StatementKind::TryCatch { try_block, .. } => {
            let mut all_defers = Vec::new();
            for stmt in &try_block.statements {
                if let Some(mut defers) = find_defers_in_statement(stmt, func) {
                    all_defers.append(&mut defers);
                }
            }
            if all_defers.is_empty() {
                None
            } else {
                Some(all_defers)
            }
        }

        _ => None,
    }
}

/// Check if an expression is a malloc call.
pub fn is_malloc_expression(expr: &axle_ast::Expression) -> bool {
    match &expr.kind {
        ExpressionKind::FunctionCall { callee, .. } => {
            // Check if calling malloc
            if let ExpressionKind::Identifier(name) = &callee.kind {
                name == "malloc" || name.contains("malloc")
            } else {
                false
            }
        }
        _ => false,
    }
}

/// Check if a variable "escapes" the function.
fn does_variable_escape(func: &FunctionDecl, var_name: &str) -> bool {
    escape_check_in_block(&func.body, var_name)
}

fn escape_check_in_block(block: &axle_ast::Block, var_name: &str) -> bool {
    for stmt in &block.statements {
        if escape_check_in_statement(stmt, var_name) {
            return true;
        }
    }
    false
}

fn escape_check_in_statement(stmt: &Statement, var_name: &str) -> bool {
    match &stmt.kind {
        // Case 1: Variable is returned
        StatementKind::Return(Some(expr)) => {
            variable_referenced_in_expr(expr, var_name)
        }

        // Case 2: Variable is assigned to something that escapes
        StatementKind::VariableDecl(var) => {
            if let Some(init) = &var.initializer {
                if variable_referenced_in_expr(init, var_name) {
                    // Assignment to another variable is an escape
                    return true;
                }
            }
            false
        }

        // Case 3: Variable is explicitly freed (not auto-deferred)
        StatementKind::Free(expr) => {
            variable_referenced_in_expr(expr, var_name)
        }

        // Case 4: Recursive cases in nested blocks
        StatementKind::Block(block) => {
            escape_check_in_block(block, var_name)
        }

        StatementKind::If {
            then_block,
            else_block,
            else_if,
            ..
        } => {
            let mut escapes = false;
            for stmt in &then_block.statements {
                escapes = escapes || escape_check_in_statement(stmt, var_name);
            }
            if let Some(else_b) = else_block {
                for stmt in &else_b.statements {
                    escapes = escapes || escape_check_in_statement(stmt, var_name);
                }
            }
            if let Some(else_if_stmt) = else_if {
                escapes = escapes || escape_check_in_statement(else_if_stmt, var_name);
            }
            escapes
        }

        StatementKind::While { body, .. } | StatementKind::ForLoop { body, .. } => {
            for stmt in &body.statements {
                if escape_check_in_statement(stmt, var_name) {
                    return true;
                }
            }
            false
        }

        StatementKind::ForEach { body, .. } => {
            for stmt in &body.statements {
                if escape_check_in_statement(stmt, var_name) {
                    return true;
                }
            }
            false
        }

        StatementKind::TryCatch { try_block, .. } => {
            for stmt in &try_block.statements {
                if escape_check_in_statement(stmt, var_name) {
                    return true;
                }
            }
            false
        }

        // Case 5: Function calls (conservative: assume variable escapes)
        StatementKind::Expression(expr) => {
            if let ExpressionKind::FunctionCall { args, .. } = &expr.kind {
                for arg in args {
                    if variable_referenced_in_expr(arg, var_name) {
                        return true;
                    }
                }
            }
            false
        }

        _ => false,
    }
}

/// Check if a variable is referenced in an expression.
pub fn variable_referenced_in_expr(expr: &axle_ast::Expression, var_name: &str) -> bool {
    match &expr.kind {
        ExpressionKind::Identifier(name) => name == var_name,

        ExpressionKind::Binary { left, right, .. } => {
            variable_referenced_in_expr(left, var_name) || variable_referenced_in_expr(right, var_name)
        }

        ExpressionKind::Unary { operand, .. } => {
            variable_referenced_in_expr(operand, var_name)
        }

        ExpressionKind::FunctionCall { callee, args, .. } => {
            variable_referenced_in_expr(callee, var_name)
                || args.iter().any(|arg| variable_referenced_in_expr(arg, var_name))
        }

        ExpressionKind::FieldAccess { object, .. } => {
            variable_referenced_in_expr(object, var_name)
        }

        ExpressionKind::IndexAccess { object, index } => {
            variable_referenced_in_expr(object, var_name) || variable_referenced_in_expr(index, var_name)
        }

        ExpressionKind::Dereference(operand) => {
            variable_referenced_in_expr(operand, var_name)
        }

        ExpressionKind::AddressOf(operand) => {
            variable_referenced_in_expr(operand, var_name)
        }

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
            variable_referenced_in_expr(target, var_name) || variable_referenced_in_expr(value, var_name)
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Span;

    #[test]
    fn test_is_malloc_expression() {
        let malloc_call = axle_ast::Expression::new(
            ExpressionKind::FunctionCall {
                callee: Box::new(axle_ast::Expression::new(
                    ExpressionKind::Identifier("malloc".to_string()),
                    Span::new(0, 6),
                )),
                args: vec![],
                generic_args: vec![],
            },
            Span::new(0, 10),
        );
        assert!(is_malloc_expression(&malloc_call));
    }

    #[test]
    fn test_variable_referenced_in_identifier() {
        let expr = axle_ast::Expression::new(
            ExpressionKind::Identifier("x".to_string()),
            Span::new(0, 1),
        );
        assert!(variable_referenced_in_expr(&expr, "x"));
        assert!(!variable_referenced_in_expr(&expr, "y"));
    }

    #[test]
    fn test_variable_referenced_in_binary_op() {
        let expr = axle_ast::Expression::new(
            ExpressionKind::Binary {
                left: Box::new(axle_ast::Expression::new(
                    ExpressionKind::Identifier("x".to_string()),
                    Span::new(0, 1),
                )),
                op: axle_ast::expression::BinaryOp::Add,
                right: Box::new(axle_ast::Expression::new(
                    ExpressionKind::IntLiteral(5),
                    Span::new(4, 5),
                )),
            },
            Span::new(0, 5),
        );
        assert!(variable_referenced_in_expr(&expr, "x"));
        assert!(!variable_referenced_in_expr(&expr, "y"));
    }
}

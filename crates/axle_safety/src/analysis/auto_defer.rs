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

use super::expr_walker;
use crate::cfg::{BlockId, CFG};
use axle_ast::{ExpressionKind, FunctionDecl, Statement, StatementKind};

/// Instruction to defer a free() call for a variable.
/// TODO(05-SAFETY.md): Will be used when codegen integrates defers into AST.
#[derive(Debug, Clone)]
pub struct DeferInstruction {
    pub variable: String,
    pub block_id: BlockId,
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

fn find_defers_in_statement(
    stmt: &Statement,
    func: &FunctionDecl,
) -> Option<Vec<DeferInstruction>> {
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
                            block_id: BlockId::new(0),
                        }]);
                    }
                }
            }
            None
        }

        StatementKind::Block(block) => {
            let defers = scan_block_for_defers(block, func);
            if defers.is_empty() {
                None
            } else {
                Some(defers)
            }
        }

        StatementKind::If {
            then_block,
            else_block,
            else_if,
            ..
        } => {
            let mut all_defers = scan_block_for_defers(then_block, func);
            if let Some(else_b) = else_block {
                all_defers.extend(scan_block_for_defers(else_b, func));
            }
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

        StatementKind::While { body, .. }
        | StatementKind::ForLoop { body, .. }
        | StatementKind::ForOf { body, .. }
        | StatementKind::ForIn { body, .. } => {
            let defers = scan_block_for_defers(body, func);
            if defers.is_empty() {
                None
            } else {
                Some(defers)
            }
        }

        StatementKind::TryCatch { try_block, catches } => {
            let mut all_defers = scan_block_for_defers(try_block, func);
            for catch in catches {
                all_defers.extend(scan_block_for_defers(&catch.body, func));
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

/// Scan a block for deferrables and return collected instructions.
fn scan_block_for_defers(block: &axle_ast::Block, func: &FunctionDecl) -> Vec<DeferInstruction> {
    let mut defers = Vec::new();
    for stmt in &block.statements {
        if let Some(mut stmtdefers) = find_defers_in_statement(stmt, func) {
            defers.append(&mut stmtdefers);
        }
    }
    defers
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
            expr_walker::variable_referenced_in_expr(expr, var_name)
        }

        // Case 2: Variable is assigned to something that escapes
        StatementKind::VariableDecl(var) => {
            if let Some(init) = &var.initializer {
                if expr_walker::variable_referenced_in_expr(init, var_name) {
                    // Assignment to another variable is an escape
                    return true;
                }
            }
            false
        }

        // Case 3: Variable is explicitly freed (not auto-deferred)
        StatementKind::Free(expr) => expr_walker::variable_referenced_in_expr(expr, var_name),

        // Case 4: Recursive cases in nested blocks
        StatementKind::Block(block) => escape_check_in_block(block, var_name),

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

        StatementKind::While { body, .. }
        | StatementKind::ForLoop { body, .. }
        | StatementKind::ForOf { body, .. }
        | StatementKind::ForIn { body, .. } => {
            for stmt in &body.statements {
                if escape_check_in_statement(stmt, var_name) {
                    return true;
                }
            }
            false
        }

        StatementKind::TryCatch { try_block, catches } => {
            for stmt in &try_block.statements {
                if escape_check_in_statement(stmt, var_name) {
                    return true;
                }
            }
            for catch in catches {
                for stmt in &catch.body.statements {
                    if escape_check_in_statement(stmt, var_name) {
                        return true;
                    }
                }
            }
            false
        }

        // Case 5: Function calls (conservative: assume variable escapes)
        StatementKind::Expression(expr) => {
            if let ExpressionKind::FunctionCall { args, .. } = &expr.kind {
                for arg in args {
                    if expr_walker::variable_referenced_in_expr(arg, var_name) {
                        return true;
                    }
                }
            }
            false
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
        let expr =
            axle_ast::Expression::new(ExpressionKind::Identifier("x".to_string()), Span::new(0, 1));
        assert!(expr_walker::variable_referenced_in_expr(&expr, "x"));
        assert!(!expr_walker::variable_referenced_in_expr(&expr, "y"));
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
        assert!(expr_walker::variable_referenced_in_expr(&expr, "x"));
        assert!(!expr_walker::variable_referenced_in_expr(&expr, "y"));
    }
}

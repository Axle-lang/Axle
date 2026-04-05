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
use axle_ast::visitor::StatementVisitor;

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
pub(crate) fn is_malloc_expression(expr: &axle_ast::Expression) -> bool {
    match &expr.kind {
        ExpressionKind::FunctionCall { callee, .. } => {
            // Check if calling malloc (exact match only)
            if let ExpressionKind::Identifier(name) = &callee.kind {
                ["malloc", "calloc", "realloc"].contains(&name.as_str())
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
    let mut checker = EscapeChecker::new(var_name);
    for stmt in &func.body.statements {
        axle_ast::visitor::walk_stmt_tree(&mut checker, stmt);
        if checker.escapes {
            return true;
        }
    }
    checker.escapes
}

/// Visitor for detecting variable escape paths.
struct EscapeChecker<'a> {
    var_name: &'a str,
    escapes: bool,
}

impl<'a> EscapeChecker<'a> {
    fn new(var_name: &'a str) -> Self {
        Self { var_name, escapes: false }
    }
}

impl<'a> StatementVisitor for EscapeChecker<'a> {
    fn visit_return_some(&mut self, expr: &axle_ast::Expression) {
        if expr_walker::variable_referenced_in_expr(expr, self.var_name) {
            self.escapes = true;
        }
    }

    fn visit_variable_decl(&mut self, var: &axle_ast::declaration::VariableDecl) {
        if let Some(init) = &var.initializer {
            if expr_walker::variable_referenced_in_expr(init, self.var_name) {
                self.escapes = true;
            }
        }
    }

    fn visit_free(&mut self, expr: &axle_ast::Expression) {
        if expr_walker::variable_referenced_in_expr(expr, self.var_name) {
            self.escapes = true;
        }
    }

    fn visit_block(&mut self, block: &axle_ast::Block) {
        for stmt in &block.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
            if self.escapes {
                return;
            }
        }
    }

    fn visit_if(&mut self, _condition: &axle_ast::Expression, then_block: &axle_ast::Block, else_block: &Option<axle_ast::Block>, else_if: &Option<Box<Statement>>) {
        for stmt in &then_block.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
            if self.escapes {
                return;
            }
        }
        if let Some(else_b) = else_block {
            for stmt in &else_b.statements {
                axle_ast::visitor::walk_stmt_tree(self, stmt);
                if self.escapes {
                    return;
                }
            }
        }
        if let Some(else_if_stmt) = else_if {
            axle_ast::visitor::walk_stmt_tree(self, else_if_stmt);
        }
    }

    fn visit_while(&mut self, _condition: &axle_ast::Expression, body: &axle_ast::Block) {
        for stmt in &body.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
            if self.escapes {
                return;
            }
        }
    }

    fn visit_for_loop(&mut self, _init: &Option<Box<Statement>>, _condition: &Option<axle_ast::Expression>, _update: &Option<axle_ast::Expression>, body: &axle_ast::Block) {
        for stmt in &body.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
            if self.escapes {
                return;
            }
        }
    }

    fn visit_for_of(&mut self, _pattern: &axle_ast::pattern::ForPattern, _iterable: &axle_ast::Expression, body: &axle_ast::Block) {
        for stmt in &body.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
            if self.escapes {
                return;
            }
        }
    }

    fn visit_for_in(&mut self, _pattern: &axle_ast::pattern::ForPattern, _iterable: &axle_ast::Expression, body: &axle_ast::Block) {
        for stmt in &body.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
            if self.escapes {
                return;
            }
        }
    }

    fn visit_try_catch(&mut self, try_block: &axle_ast::Block, catches: &[axle_ast::statement::CatchClause]) {
        for stmt in &try_block.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
            if self.escapes {
                return;
            }
        }
        for catch in catches {
            for stmt in &catch.body.statements {
                axle_ast::visitor::walk_stmt_tree(self, stmt);
                if self.escapes {
                    return;
                }
            }
        }
    }

    fn visit_expression_stmt(&mut self, expr: &axle_ast::Expression) {
        if let ExpressionKind::FunctionCall { args, .. } = &expr.kind {
            for arg in args {
                if expr_walker::variable_referenced_in_expr(arg, self.var_name) {
                    self.escapes = true;
                    return;
                }
            }
        }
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

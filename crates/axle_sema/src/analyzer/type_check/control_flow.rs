//! Control-flow statement type-checks: if / for / while / do-while /
//! for-of-or-in / return.

use crate::{ScopeKind, SemanticError, SemanticResult, Symbol, SymbolKind, TypeChecker};
use axle_ast::{AxleType, Block, Mutability, Statement, StatementKind};

impl crate::Analyzer {
    pub(super) fn check_return(
        &mut self,
        expr_opt: &mut Option<axle_ast::Expression>,
        stmt_span: axle_ast::Span,
    ) -> SemanticResult<()> {
        if let Some(expr) = expr_opt {
            let expr_span = expr.span;
            let expr_type = self.infer_expr_type(expr)?;
            if let Some(return_type) = self.current_return_type() {
                if !TypeChecker::is_assignable(return_type, &expr_type) {
                    let expected = return_type.to_string();
                    self.errors.push(SemanticError::return_type_mismatch(
                        expected,
                        expr_type.to_string(),
                        expr_span,
                    ));
                }
            }
        } else if let Some(return_type) = self.current_return_type() {
            if *return_type != AxleType::Void {
                self.errors.push(SemanticError::new(
                    crate::error::ErrorCode::E0009,
                    "Missing return value",
                    stmt_span,
                ));
            }
        }
        Ok(())
    }

    /// Type-check an if/else-if/else statement.
    pub(super) fn check_if(
        &mut self,
        condition: &mut axle_ast::Expression,
        then_block: &mut Block,
        else_block: &mut Option<Block>,
        else_if: &mut Option<Box<Statement>>,
    ) -> SemanticResult<()> {
        self.check_boolean_condition_strict(condition, "If")?;
        self.check_block(then_block)?;
        if let Some(else_b) = else_block {
            self.check_block(else_b)?;
        }
        if let Some(else_if_stmt) = else_if {
            self.check_statement(else_if_stmt)?;
        }
        Ok(())
    }

    /// Type-check a C-style `for` loop.
    pub(super) fn check_for_loop(
        &mut self,
        init: &mut Option<Box<Statement>>,
        condition: &mut Option<axle_ast::Expression>,
        update: &mut Option<axle_ast::Expression>,
        body: &mut Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);
        self.push_loop_ctx();

        if let Some(init_stmt) = init {
            self.check_statement(init_stmt)?;
        }

        if let Some(cond) = condition {
            self.check_boolean_condition_strict(cond, "For loop")?;
        }

        self.check_block(body)?;

        // Update expression is type-checked for errors; its type is unused.
        if let Some(upd) = update {
            self.infer_expr_type(upd).map(|_| ())?;
        }

        self.pop_loop_ctx();
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Helper: Type-check a while loop condition and body.
    /// Ensures loop scope is properly entered/exited and condition is boolean.
    pub(super) fn check_while_loop(
        &mut self,
        condition: &mut axle_ast::Expression,
        body: &mut Block,
    ) -> SemanticResult<()> {
        // Analyze condition BEFORE entering loop scope so identifier types are recorded
        // in the correct context (the outer scope where variables are defined)
        self.check_loop_condition(condition, "While")?;

        self.symbol_table.enter_scope(ScopeKind::Loop);
        self.push_loop_ctx();
        let result = self.check_block(body);
        self.pop_loop_ctx();
        self.symbol_table.exit_scope();
        result
    }

    /// Helper: Type-check a do-while loop body and condition.
    /// Ensures loop scope is properly entered/exited and condition is boolean.
    pub(super) fn check_do_while_loop(
        &mut self,
        body: &mut Block,
        condition: &mut axle_ast::Expression,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);
        self.push_loop_ctx();
        let body_result = self.check_block(body);
        self.pop_loop_ctx();
        self.symbol_table.exit_scope();

        // Analyze condition AFTER exiting loop scope so identifier types are recorded
        // in the correct context (the outer scope where variables are defined)
        self.check_loop_condition(condition, "Do-while")?;

        body_result
    }

    /// Helper: Validate that a loop condition is boolean — strict form.
    ///
    /// Used by `if` and C-style `for`: the condition must be exactly
    /// `AxleType::Boolean`. Anything else — including `Inferred` —
    pub(crate) fn check_for_iter(
        &mut self,
        pattern: &axle_ast::pattern::ForPattern,
        iterable: &mut axle_ast::Expression,
        body: &mut Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);
        self.push_loop_ctx();
        // Type-check iterable and infer element type
        let iterable_span = iterable.span;
        let iterable_type = self.infer_expr_type(iterable)?;

        // Extract element type from iterable (shared with type_infer.rs)
        let element_type = self.infer_iter_element_type(iterable, iterable_type)?;

        // Bind loop variable(s) into scope
        // FIX: Propagate errors instead of silently ignoring them
        match pattern {
            axle_ast::pattern::ForPattern::Identifier(name) => {
                if let Err(e) = self.symbol_table.define(Symbol {
                    name: name.clone(),
                    kind: SymbolKind::Variable,
                    symbol_type: element_type,
                    span: iterable_span,
                    mutability: Mutability::Mutable,
                    is_shared: false,
                    is_initialized: true,
                }) {
                    self.errors.extend(e);
                }
            }
            axle_ast::pattern::ForPattern::Destructure(names) => {
                for name in names {
                    if let Err(e) = self.symbol_table.define(Symbol {
                        name: name.clone(),
                        kind: SymbolKind::Variable,
                        symbol_type: element_type.clone(),
                        span: iterable_span,
                        mutability: Mutability::Mutable,
                        is_shared: false,
                        is_initialized: true,
                    }) {
                        self.errors.extend(e);
                    }
                }
            }
        }

        self.check_block(body)?;
        self.pop_loop_ctx();
        self.symbol_table.exit_scope();
        Ok(())
    }

}

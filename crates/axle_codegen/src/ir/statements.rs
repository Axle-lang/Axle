//! Statement code generation dispatcher.
//!
//! Routes AST statements to specialized codegen modules:
//! - Variable declarations → variables module
//! - Control flow (if, block, break, continue, return) → control_flow module
//! - Loops (while, for, for-of, for-in, do-while) → loops module
//! - Memory (defer, free) → variables module

use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::{ExpressionKind, Statement, StatementKind};

impl<'ctx> Codegen<'ctx> {
    /// Dispatch statement code generation to appropriate submodule.
    pub fn codegen_statement(&mut self, stmt: &Statement) -> Result<(), CodegenError> {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => self.codegen_variable_decl(v),

            StatementKind::Expression(expr) => {
                // Expression statements may be void (e.g., function calls that don't return)
                // We still try to codegen them for their side effects
                match self.codegen_expression(expr) {
                    Ok(_) => Ok(()),
                    Err(CodegenError::VoidValueExpected { .. }) => {
                        // This is a void function call in expression statement context
                        // which is valid - emit the call without a return value
                        if let ExpressionKind::FunctionCall { callee, args, .. } = &expr.kind {
                            self.emit_void_function_call(callee, args, expr.span)
                        } else {
                            Err(CodegenError::VoidValueExpected { span: expr.span })
                        }
                    }
                    Err(e) => Err(e),
                }
            }

            StatementKind::Return(expr) => self.codegen_return(expr),

            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            } => self.codegen_if_statement(condition, then_block, else_block, else_if),

            StatementKind::While { condition, body } => self.codegen_while_loop(condition, body),

            StatementKind::ForLoop {
                init,
                condition,
                update,
                body,
            } => self.codegen_for_loop(init, condition, update, body),

            StatementKind::ForOf {
                pattern,
                iterable,
                body,
            } => self.codegen_for_of(pattern, iterable, body),

            StatementKind::ForIn {
                pattern,
                iterable,
                body,
            } => self.codegen_for_in(pattern, iterable, body),

            StatementKind::DoWhile { body, condition } => self.codegen_do_while(body, condition),

            StatementKind::Block(block) => self.codegen_block(block),

            StatementKind::Break => self.codegen_break(),

            StatementKind::Continue => self.codegen_continue(),

            StatementKind::Defer(deferred_stmt) => self.codegen_defer(deferred_stmt),

            StatementKind::Free(expr) => self.codegen_free(expr),

            // Out of MVP scope
            StatementKind::Switch {
                value,
                cases,
                default,
            } => self.codegen_switch(value, cases, default),
            StatementKind::Match { value, arms } => {
                self.codegen_match(value, arms)?;
                Ok(())
            }
            StatementKind::Throw(expr) => self.codegen_throw(expr),
            StatementKind::TryCatch { try_block, catches } => {
                self.codegen_try_catch(try_block, catches)
            }
            StatementKind::TryResources { resources, body } => {
                self.codegen_try_resources(resources, body)
            }
            StatementKind::Synchronized { lock, body } => {
                if let Some(lock_expr) = lock {
                    self.codegen_synchronized(lock_expr, body)
                } else {
                    // No explicit lock, just execute body
                    self.codegen_block(body)?;
                    Ok(())
                }
            }
            StatementKind::Unset(name) => self.codegen_unset_stmt(name, stmt.span),
            StatementKind::Declaration(decl) => self.codegen_nested_declaration(decl),
            StatementKind::SuperCall { args } => self.codegen_super_call(args, stmt.span),
        }
    }

    /// Codegen all statements in a block without managing scope.
    ///
    /// Convenience helper to reduce boilerplate for the common pattern:
    /// `for stmt in &stmts { self.codegen_statement(stmt)?; }`
    ///
    /// # Arguments
    /// * `stmts` - The statements to codegen
    ///
    /// # Returns
    /// - `Ok(())` if all statements were codegenned successfully
    /// - `Err` if any statement fails
    pub(crate) fn codegen_statements(&mut self, stmts: &[Statement]) -> Result<(), CodegenError> {
        for stmt in stmts {
            self.codegen_statement(stmt)?;
        }
        Ok(())
    }
}

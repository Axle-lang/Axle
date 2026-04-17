//! Statement code generation dispatcher.
//!
//! Routes AST statements to specialized codegen modules:
//! - Variable declarations → variables module
//! - Control flow (if, block, break, continue, return) → control_flow module
//! - Loops (while, for, for-of, for-in, do-while) → loops module
//! - Memory (defer, free) → variables module

use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::{Block, Expression, ExpressionKind, Statement, StatementKind};

impl<'ctx> Codegen<'ctx> {
    /// Dispatch statement code generation to appropriate submodule.
    pub fn codegen_statement(&mut self, stmt: &Statement) -> Result<(), CodegenError> {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => self.codegen_variable_decl(v),

            StatementKind::Expression(expr) => self.codegen_expression_statement(expr),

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

            StatementKind::Switch {
                value,
                cases,
                default,
            } => self.codegen_switch(value, cases, default),
            StatementKind::Throw(expr) => self.codegen_throw(expr),
            StatementKind::TryCatch { try_block, catches } => {
                self.codegen_try_catch(try_block, catches)
            }
            StatementKind::TryResources { resources, body } => {
                self.codegen_try_resources(resources, body)
            }
            StatementKind::Synchronized { lock, body } => {
                self.codegen_synchronized_statement(lock.as_deref(), body)
            }
            StatementKind::Unset(name) => self.codegen_unset_stmt(name, stmt.span),
            StatementKind::Declaration(decl) => self.codegen_nested_declaration(decl),
            StatementKind::SuperCall { args } => self.codegen_super_call(args, stmt.span),
        }
    }

    /// Codegen an expression-statement: emit the expression purely for its
    /// side effects, tolerating a `VoidValueExpected` only when the
    /// expression was a direct function call (in which case we re-route
    /// through [`emit_void_function_call`]).
    fn codegen_expression_statement(&mut self, expr: &Expression) -> Result<(), CodegenError> {
        match self.codegen_expression(expr) {
            Ok(_) => Ok(()),
            Err(CodegenError::VoidValueExpected { .. }) => self.recover_void_function_call(expr),
            Err(other) => Err(other),
        }
    }

    /// Fallback path for a void-valued function call that surfaced as
    /// `VoidValueExpected`. Only a bare `FunctionCall` is recoverable —
    /// any other expression shape keeps the original error.
    fn recover_void_function_call(&mut self, expr: &Expression) -> Result<(), CodegenError> {
        match &expr.kind {
            ExpressionKind::FunctionCall { callee, args, .. } => {
                self.emit_void_function_call(callee, args, expr.span)
            }
            _ => Err(CodegenError::VoidValueExpected { span: expr.span }),
        }
    }

    /// Codegen a `synchronized` block, with or without an explicit lock
    /// expression. Without a lock, the block is emitted as a plain
    /// scope.
    fn codegen_synchronized_statement(
        &mut self,
        lock: Option<&Expression>,
        body: &Block,
    ) -> Result<(), CodegenError> {
        match lock {
            Some(lock_expr) => self.codegen_synchronized(lock_expr, body),
            None => self.codegen_block(body),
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

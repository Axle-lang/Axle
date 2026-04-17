//! Pass 2: Type checking of statements and expressions.
//!
//! Validates type consistency: function bodies return the declared
//! type, loop conditions are boolean, variable initializers match
//! their declared types, etc.
//!
//! The per-concern split:
//! - [`function_body`] — `check_function_body` + `check_block`
//! - [`variable_decl`] — local `let` declarations and type resolution
//! - [`control_flow`] — if/for/while/do-while/for-of-or-in/return
//! - [`nested_decl`] — nested `fn`/`struct`/`class` inside function bodies
//! - [`bool_condition`] — strict and tolerant boolean-condition helpers
//! - [`terminators`] — `block_has_return` / `if_chain_terminates`
//! - This file — Pass 2 entry point + `check_statement` dispatcher

mod bool_condition;
mod control_flow;
mod function_body;
mod nested_decl;
pub(crate) mod terminators;
mod variable_decl;

use crate::{ScopeKind, SemanticError, SemanticResult, Symbol, SymbolKind};
use axle_ast::{AxleType, Block, Mutability, Program, Statement, StatementKind};

/// Pass 2 implementation: type-check statements and expressions.
impl crate::Analyzer {
    /// Pass 2 — type-check all function bodies in the program.
    ///
    /// Global `Variable` declarations are collected in pass 1; their
    /// type-compat checks happen as part of expression inference in
    /// pass 3 when the initializer is walked.
    pub(crate) fn check_types(&mut self, program: &mut Program) -> SemanticResult<()> {
        for decl in &mut program.declarations {
            let decl_span = decl.span;
            if let axle_ast::DeclarationKind::Function(func) = &mut decl.kind {
                self.check_function_body(func, decl_span)?;
            }
        }
        Ok(())
    }

    /// Dispatcher: type-check a single statement and recurse into its
    /// children.
    pub(crate) fn check_statement(&mut self, stmt: &mut Statement) -> SemanticResult<()> {
        let stmt_span = stmt.span;
        match &mut stmt.kind {
            StatementKind::VariableDecl(v) => self.check_variable_decl_stmt(v, stmt_span),
            StatementKind::Expression(expr) => {
                // Type-check the expression for its side effects (e.g., a call
                // that might produce an error). Accumulate errors instead of discarding.
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            StatementKind::Return(expr_opt) => self.check_return(expr_opt, stmt_span),
            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            } => self.check_if(condition, then_block, else_block, else_if),
            StatementKind::ForLoop {
                init,
                condition,
                update,
                body,
            } => self.check_for_loop(init, condition, update, body),
            StatementKind::ForOf {
                pattern,
                iterable,
                body,
            } => self.check_for_iter(pattern, iterable, body),
            StatementKind::ForIn {
                pattern,
                iterable,
                body,
            } => self.check_for_iter(pattern, iterable, body),
            StatementKind::Break => {
                if !self.in_loop() {
                    self.errors
                        .push(SemanticError::break_outside_loop(stmt_span));
                }
                Ok(())
            }
            StatementKind::Continue => {
                if !self.in_loop() {
                    self.errors
                        .push(SemanticError::continue_outside_loop(stmt_span));
                }
                Ok(())
            }
            StatementKind::Block(block) => self.check_block(block),
            StatementKind::While { condition, body } => self.check_while_loop(condition, body),
            StatementKind::DoWhile { body, condition } => self.check_do_while_loop(body, condition),
            StatementKind::Declaration(decl) => {
                self.check_nested_declaration(&mut decl.kind, stmt_span)
            }
            StatementKind::Switch {
                value,
                cases,
                default,
            } => {
                if let Err(e) = self.infer_expr_type(value) {
                    self.errors.extend(e);
                }
                for case in cases {
                    self.check_block(&mut case.body)?;
                }
                if let Some(default_block) = default {
                    self.check_block(default_block)?;
                }
                Ok(())
            }
            StatementKind::Throw(expr) => {
                // Set throw context so undefined exception constructors don't produce errors.
                self.push_throw_ctx();
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
                self.pop_throw_ctx();
                Ok(())
            }
            StatementKind::Defer(inner) => {
                let inner_span = inner.span;
                match &inner.kind {
                    StatementKind::Free(_) | StatementKind::Expression(_) => {}
                    _ => {
                        self.errors.push(SemanticError::invalid_defer(inner_span));
                    }
                }
                self.check_statement(inner)
            }
            StatementKind::Free(expr) => {
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            StatementKind::TryCatch { try_block, catches } => {
                self.check_block(try_block)?;
                for catch_clause in catches {
                    self.symbol_table.enter_scope(ScopeKind::Block);
                    let catch_symbol = Symbol {
                        name: catch_clause.variable_name.clone(),
                        kind: SymbolKind::Variable,
                        symbol_type: catch_clause.exception_type.clone(),
                        span: catch_clause.span,
                        mutability: Mutability::Mutable,
                        is_shared: false,
                        is_initialized: true,
                    };
                    if let Err(e) = self.symbol_table.define(catch_symbol) {
                        self.errors.extend(e);
                    }
                    for stmt in &mut catch_clause.body.statements {
                        self.check_statement(stmt)?;
                    }
                    self.symbol_table.exit_scope();
                }
                Ok(())
            }
            StatementKind::TryResources { resources: _, body } => {
                self.check_block(body)?;
                Ok(())
            }
            StatementKind::Synchronized { lock, body } => {
                if let Some(lock_expr) = lock {
                    if let Err(e) = self.infer_expr_type(lock_expr) {
                        self.errors.extend(e);
                    }
                }
                self.check_block(body)?;
                Ok(())
            }
            StatementKind::SuperCall { args } => {
                for arg in args {
                    if let Err(e) = self.infer_expr_type(arg) {
                        self.errors.extend(e);
                    }
                }
                Ok(())
            }
            StatementKind::Unset(_name) => {
                // Unset just removes a variable from scope; no expression type checking needed.
                Ok(())
            }
        }
    }
}

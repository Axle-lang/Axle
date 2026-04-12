//! Pass 2: Type checking of statements and expressions.
//!
//! Validates type consistency throughout the program, ensuring that:
//! - Function bodies have correct return types
//! - Loop conditions are boolean
//! - Variable initializers match declared types

use crate::{NodeKey, ScopeKind, SemanticError, SemanticResult, Symbol, SymbolKind, TypeChecker};
use axle_ast::{AxleType, Block, Expression, Mutability, Program, Statement, StatementKind};

/// Pass 2 implementation: type-check statements and expressions.
impl crate::Analyzer {
    /// Pass 2 — type-check all function bodies in the program.
    ///
    /// Global `Variable` declarations are collected in pass 1; their
    /// initializer types are not yet validated here (deferred to pass 3).
    pub(crate) fn check_types(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let axle_ast::DeclarationKind::Function(func) = &decl.kind {
                self.check_function_body(func)?;
            }
        }
        Ok(())
    }

    /// Type-check a single function declaration: open a named scope, bind
    /// parameters, check the body, then restore the enclosing context.
    fn check_function_body(&mut self, func: &axle_ast::FunctionDecl) -> SemanticResult<()> {
        self.current_function_return_type = Some(func.return_type.clone());
        // Use a named function scope so `current_function()` resolves correctly.
        self.symbol_table.enter_function_scope(func.name.clone());

        for param in &func.params {
            let param_symbol = Symbol {
                name: param.name.clone(),
                kind: SymbolKind::Variable,
                symbol_type: param.param_type.clone(),
                span: param.span,
                mutability: Mutability::Const,
                is_shared: false,
                is_initialized: true,
            };
            self.symbol_table.define(param_symbol)?;
        }

        self.check_block(&func.body)?;

        self.symbol_table.exit_scope();
        self.current_function_return_type = None;
        Ok(())
    }

    /// Check all statements in a block inside a new block scope.
    pub(crate) fn check_block(&mut self, block: &Block) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Block);
        for stmt in &block.statements {
            self.check_statement(stmt)?;
        }
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Dispatch a single statement to its type-checking handler.
    fn check_statement(&mut self, stmt: &Statement) -> SemanticResult<()> {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => self.check_variable_decl_stmt(v, stmt.span),
            StatementKind::Expression(expr) => {
                // Type-check the expression for its side effects (e.g., a call
                // that might produce an error). Accumulate errors instead of discarding.
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            StatementKind::Return(expr_opt) => self.check_return(expr_opt, stmt.span),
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
                if !self.symbol_table.is_in_loop() {
                    self.errors
                        .push(SemanticError::break_outside_loop(stmt.span));
                }
                Ok(())
            }
            StatementKind::Continue => {
                if !self.symbol_table.is_in_loop() {
                    self.errors
                        .push(SemanticError::continue_outside_loop(stmt.span));
                }
                Ok(())
            }
            StatementKind::Block(block) => self.check_block(block),
            StatementKind::While { condition, body } => self.check_while_loop(condition, body),
            StatementKind::DoWhile { body, condition } => self.check_do_while_loop(body, condition),
            StatementKind::Switch { .. }
            | StatementKind::Match { .. }
            | StatementKind::Defer(_)
            | StatementKind::Unset(_)
            | StatementKind::Free(_)
            | StatementKind::Throw(_)
            | StatementKind::TryCatch { .. }
            | StatementKind::TryResources { .. }
            | StatementKind::Synchronized { .. }
            | StatementKind::Declaration(_)
            | StatementKind::SuperCall { .. } => {
                // Statements not yet handled will be implemented in phase 05 (Safety analysis).
                Ok(())
            }
        }
    }

    /// Type-check a local variable declaration.
    ///
    /// Validates that the initializer type is compatible with the declared type
    /// (if present), then registers the variable in the current scope.
    fn check_variable_decl_stmt(
        &mut self,
        v: &axle_ast::VariableDecl,
        stmt_span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let symbol_type = self.resolve_variable_type(v)?;
        self.record_variable_in_type_map(v, &symbol_type);
        self.define_variable_symbol(v, symbol_type, stmt_span)
    }

    /// Resolve the type of a variable declaration: explicit type or inferred from initializer.
    fn resolve_variable_type(&mut self, v: &axle_ast::VariableDecl) -> SemanticResult<AxleType> {
        let mut symbol_type = v.var_type.clone().unwrap_or(AxleType::Inferred);

        if let Some(init) = &v.initializer {
            let init_type = self.infer_expr_type(init)?;
            if let Some(declared_type) = &v.var_type {
                if !TypeChecker::is_assignable(declared_type, &init_type) {
                    self.errors.push(SemanticError::type_mismatch(
                        format!(
                            "Type mismatch: expected {}, found {}",
                            TypeChecker::type_display(declared_type),
                            TypeChecker::type_display(&init_type)
                        ),
                        init.span,
                    ));
                }
            } else if symbol_type == AxleType::Inferred {
                // Use inferred type from initializer if no explicit type annotation
                symbol_type = init_type.clone();
            }
        }

        Ok(symbol_type)
    }

    /// Record variable type in type_map for codegen lookups.
    fn record_variable_in_type_map(&mut self, v: &axle_ast::VariableDecl, symbol_type: &AxleType) {
        if symbol_type == &AxleType::Inferred {
            return; // Cannot record inferred-but-unresolved types
        }

        // Store with variable declaration span for codegen_variable_decl lookup
        self.type_map
            .insert(NodeKey::new(v.span.start), symbol_type.clone());

        // Also store with initializer span for expression type lookups
        if let Some(init) = &v.initializer {
            self.type_map
                .insert(NodeKey::new(init.span.start), symbol_type.clone());
        }
    }

    /// Define the variable symbol in the symbol table.
    fn define_variable_symbol(
        &mut self,
        v: &axle_ast::VariableDecl,
        symbol_type: AxleType,
        stmt_span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let symbol = Symbol {
            name: v.name.clone(),
            kind: SymbolKind::Variable,
            symbol_type,
            span: stmt_span,
            mutability: v.mutability.clone(),
            is_shared: v.is_shared,
            is_initialized: v.initializer.is_some(),
        };
        // Accumulate duplicate errors rather than aborting the pass.
        if let Err(e) = self.symbol_table.define(symbol) {
            self.errors.extend(e);
        }
        Ok(())
    }

    /// Type-check a return statement against the enclosing function's return type.
    fn check_return(
        &mut self,
        expr_opt: &Option<axle_ast::Expression>,
        stmt_span: axle_ast::Span,
    ) -> SemanticResult<()> {
        if let Some(expr) = expr_opt {
            let expr_type = self.infer_expr_type(expr)?;
            if let Some(return_type) = &self.current_function_return_type {
                if !TypeChecker::is_assignable(return_type, &expr_type) {
                    self.errors.push(SemanticError::return_type_mismatch(
                        TypeChecker::type_display(return_type),
                        TypeChecker::type_display(&expr_type),
                        expr.span,
                    ));
                }
            }
        } else if let Some(return_type) = &self.current_function_return_type {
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
    fn check_if(
        &mut self,
        condition: &axle_ast::Expression,
        then_block: &Block,
        else_block: &Option<Block>,
        else_if: &Option<Box<Statement>>,
    ) -> SemanticResult<()> {
        let cond_type = self.infer_expr_type(condition)?;
        if cond_type != AxleType::Boolean {
            self.errors.push(SemanticError::new(
                crate::error::ErrorCode::E0001,
                "If condition must be bool",
                condition.span,
            ));
        }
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
    fn check_for_loop(
        &mut self,
        init: &Option<Box<Statement>>,
        condition: &Option<axle_ast::Expression>,
        update: &Option<axle_ast::Expression>,
        body: &Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);

        if let Some(init_stmt) = init {
            self.check_statement(init_stmt)?;
        }

        if let Some(cond) = condition {
            let cond_type = self.infer_expr_type(cond)?;
            if cond_type != AxleType::Boolean {
                self.errors.push(SemanticError::new(
                    crate::error::ErrorCode::E0001,
                    "For loop condition must be bool",
                    cond.span,
                ));
            }
        }

        self.check_block(body)?;

        // Update expression is type-checked for errors; its type is unused.
        if let Some(upd) = update {
            self.infer_expr_type(upd).map(|_| ())?;
        }

        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Helper: Type-check a while loop condition and body.
    /// Ensures loop scope is properly entered/exited and condition is boolean.
    fn check_while_loop(
        &mut self,
        condition: &axle_ast::Expression,
        body: &Block,
    ) -> SemanticResult<()> {
        // Analyze condition BEFORE entering loop scope so identifier types are recorded
        // in the correct context (the outer scope where variables are defined)
        self.check_loop_condition(condition, "While")?;

        self.symbol_table.enter_scope(ScopeKind::Loop);
        let result = self.check_block(body);
        self.symbol_table.exit_scope();
        result
    }

    /// Helper: Type-check a do-while loop body and condition.
    /// Ensures loop scope is properly entered/exited and condition is boolean.
    fn check_do_while_loop(
        &mut self,
        body: &Block,
        condition: &axle_ast::Expression,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);
        let body_result = self.check_block(body);
        self.symbol_table.exit_scope();

        // Analyze condition AFTER exiting loop scope so identifier types are recorded
        // in the correct context (the outer scope where variables are defined)
        self.check_loop_condition(condition, "Do-while")?;

        body_result
    }

    /// Helper: Validate that a loop condition is boolean.
    /// Reports type mismatch error if condition is not boolean (Inferred is allowed).
    fn check_loop_condition(
        &mut self,
        condition: &axle_ast::Expression,
        loop_kind: &str,
    ) -> SemanticResult<()> {
        let cond_type = self.infer_expr_type(condition)?;

        // Boolean and Inferred are both acceptable (Inferred = will be resolved later)
        if cond_type != AxleType::Boolean && cond_type != AxleType::Inferred {
            self.errors.push(SemanticError::type_mismatch(
                &format!("{} condition must be bool", loop_kind),
                condition.span,
            ));
        }
        Ok(())
    }

    /// Type-check a `for-of` or `for-in` loop.
    pub(crate) fn check_for_iter(
        &mut self,
        pattern: &axle_ast::pattern::ForPattern,
        iterable: &axle_ast::Expression,
        body: &Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);
        // Type-check iterable and infer element type
        let iterable_type = self.infer_expr_type(iterable)?;

        // Extract element type from iterable
        let element_type = match &iterable.kind {
            // For range expressions (e.g., 0..10), infer from the left operand
            axle_ast::ExpressionKind::Binary {
                left,
                op: axle_ast::BinaryOp::Range,
                ..
            } => self.infer_expr_type(left)?,
            // For arrays/collections, try to extract the element type
            _ => {
                // If the iterable type is a generic type like ArrayList<T> or similar,
                // try to extract the generic parameter
                match &iterable_type {
                    AxleType::Named { generic_args, .. } if !generic_args.is_empty() => {
                        generic_args[0].clone()
                    }
                    _ => iterable_type,
                }
            }
        };

        // Bind loop variable(s) into scope
        // FIX: Propagate errors instead of silently ignoring them
        match pattern {
            axle_ast::pattern::ForPattern::Identifier(name) => {
                if let Err(e) = self.symbol_table.define(Symbol {
                    name: name.clone(),
                    kind: SymbolKind::Variable,
                    symbol_type: element_type,
                    span: iterable.span,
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
                        span: iterable.span,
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
        self.symbol_table.exit_scope();
        Ok(())
    }
}

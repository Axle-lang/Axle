//! Pass 2: Type checking of statements and expressions.
//!
//! Validates type consistency throughout the program, ensuring that:
//! - Function bodies have correct return types
//! - Loop conditions are boolean
//! - Variable initializers match declared types

use crate::{NodeKey, ScopeKind, SemanticError, SemanticResult, Symbol, SymbolKind, TypeChecker};
use axle_ast::{AxleType, Block, Mutability, Program, Statement, StatementKind};

/// Pass 2 implementation: type-check statements and expressions.
impl crate::Analyzer {
    /// Pass 2 — type-check all function bodies in the program.
    ///
    /// Global `Variable` declarations are collected in pass 1; their
    /// initializer types are not yet validated here (deferred to pass 3).
    pub(crate) fn check_types(&mut self, program: &mut Program) -> SemanticResult<()> {
        for decl in &mut program.declarations {
            let decl_span = decl.span;
            if let axle_ast::DeclarationKind::Function(func) = &mut decl.kind {
                self.check_function_body(func, decl_span)?;
            }
        }
        Ok(())
    }

    /// Type-check a single function declaration: open a named scope, bind
    /// parameters, check the body, then restore the enclosing context.
    fn check_function_body(&mut self, func: &mut axle_ast::FunctionDecl, decl_span: axle_ast::Span) -> SemanticResult<()> {
        self.current_function_return_type = Some(func.return_type.clone());
        // Use a named function scope so `current_function()` resolves correctly.
        self.symbol_table.enter_function_scope(func.name.clone());

        // Register generic type params as TypeAlias so T/etc. are valid types within this function.
        for gp in &func.generic_params {
            let gp_symbol = Symbol::new_declaration(
                gp.name.clone(),
                SymbolKind::TypeAlias {
                    target: Box::new(axle_ast::AxleType::Inferred),
                },
                axle_ast::AxleType::Named {
                    name: gp.name.clone(),
                    generic_args: vec![],
                },
                decl_span,
            );
            self.symbol_table.define_if_absent(gp_symbol);
        }

        // Validate return type exists (use the function declaration's span for error location)
        if let Err(e) = self.type_exists(&func.return_type, decl_span) {
            self.errors.push(e);
        }

        // Validate parameter types exist
        for param in &func.params {
            if let Err(e) = self.type_exists(&param.param_type, param.span) {
                self.errors.push(e);
            }
        }

        // Register parameters as Parameter symbols (not Variable)
        self.register_function_params_strict(func)?;

        // Check for missing return statement BEFORE walking the body (immutable read)
        // This does not handle all cases (e.g., if/else with returns), but catches obvious cases.
        let return_type = func.return_type.clone();
        let is_non_void = !matches!(return_type, AxleType::Void | AxleType::Inferred);
        let missing_return = is_non_void && !func.is_native && !block_has_return(&func.body);

        self.check_block(&mut func.body)?;

        if missing_return {
            self.errors.push(SemanticError::new(
                crate::ErrorCode::E0001,
                format!(
                    "Function '{}' with return type '{}' is missing a return statement",
                    func.name, return_type
                ),
                decl_span,
            ));
        }

        // Close the function scope: codegen does not read SymbolTable after analyze()
        self.symbol_table.exit_scope();
        self.current_function_return_type = None;
        Ok(())
    }

    /// Check all statements in a block inside a new block scope.
    /// Block scopes are closed after statements are checked to enforce scope isolation.
    pub(crate) fn check_block(&mut self, block: &mut Block) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Block);
        for stmt in &mut block.statements {
            self.check_statement(stmt)?;
        }
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Dispatch a single statement to its type-checking handler.
    /// Dispatch a single statement to its type checking handler.
    ///
    /// Error handling policy: Sub-expression errors are accumulated (continue, report all),
    /// but block/control-flow errors propagate immediately to fail fast on structural issues.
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
                if !self.symbol_table.is_in_loop() {
                    self.errors
                        .push(SemanticError::break_outside_loop(stmt_span));
                }
                Ok(())
            }
            StatementKind::Continue => {
                if !self.symbol_table.is_in_loop() {
                    self.errors
                        .push(SemanticError::continue_outside_loop(stmt_span));
                }
                Ok(())
            }
            StatementKind::Block(block) => self.check_block(block),
            StatementKind::While { condition, body } => self.check_while_loop(condition, body),
            StatementKind::DoWhile { body, condition } => self.check_do_while_loop(body, condition),
            StatementKind::Declaration(decl) => self.check_nested_declaration(&mut decl.kind, stmt_span),
            StatementKind::Switch { value, cases, default } => {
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
                // Set throw context so undefined exception constructors don't produce errors
                self.in_throw_context = true;
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
                self.in_throw_context = false;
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
                // Unset just removes a variable from scope; no expression type checking needed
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
        v: &mut axle_ast::VariableDecl,
        stmt_span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let symbol_type = self.resolve_variable_type(v)?;
        self.record_variable_in_type_map(v, &symbol_type);
        self.define_variable_symbol(v, symbol_type, stmt_span)
    }

    /// Resolve the type of a variable declaration: explicit type or inferred from initializer.
    fn resolve_variable_type(&mut self, v: &mut axle_ast::VariableDecl) -> SemanticResult<AxleType> {
        // Validate declared type exists (if present)
        if let Some(declared_type) = &v.var_type {
            if let Err(e) = self.type_exists(declared_type, v.span) {
                self.errors.push(e);
            }
        }

        let mut symbol_type = v.var_type.clone().unwrap_or(AxleType::Inferred);

        if let Some(init) = &mut v.initializer {
            let init_span = init.span;
            let init_type = self.infer_expr_type(init)?;
            if let Some(declared_type) = &v.var_type {
                if *declared_type == AxleType::Inferred {
                    // `auto` or explicit `Inferred`: use initializer type for the symbol
                    symbol_type = init_type.clone();
                } else if !self.is_type_compatible(declared_type, &init_type)
                    && !self.is_generic_type_param(&init_type)
                    && !self.is_generic_type_param(declared_type)
                {
                    self.errors.push(SemanticError::type_mismatch(
                        format!(
                            "Type mismatch: expected {}, found {}",
                            declared_type,
                            init_type
                        ),
                        init_span,
                    ));
                } else {
                    // If assignment was accepted because of class/pointer coercion
                    // (Named accepts Pointer(Named)), use the actual init type (which is Pointer)
                    // for the symbol, since that's the runtime representation
                    match (declared_type, &init_type) {
                        (AxleType::Named { name: declared_name, .. },
                         AxleType::Pointer(ptr_inner)) => {
                            if let AxleType::Named { name: init_name, .. } = ptr_inner.as_ref() {
                                if declared_name == init_name {
                                    // Class/pointer coercion: use pointer type for runtime representation
                                    symbol_type = init_type.clone();
                                }
                            }
                        }
                        _ => {
                        }
                    }
                }
            } else if symbol_type == AxleType::Inferred {
                // Use inferred type from initializer if no explicit type annotation
                symbol_type = init_type.clone();
            }
        }

        Ok(symbol_type)
    }

    /// Record variable type in type_map for codegen lookups.
    pub(crate) fn record_variable_in_type_map(&mut self, v: &axle_ast::VariableDecl, symbol_type: &AxleType) {
        if symbol_type == &AxleType::Inferred {
            return; // Cannot record inferred-but-unresolved types
        }

        // Store with variable declaration span for codegen_variable_decl lookup
        self.type_map
            .insert(NodeKey::new(v.span.start), symbol_type.clone());

        // Store with initializer span ONLY for simple literals and identifiers.
        // Avoid storing for complex expressions (field access, binary ops, etc.) to prevent
        // span collisions where the variable type overwrites types of sub-expressions.
        // Example: `let v: i32 = c.value` would otherwise store I32 at the span of `c.value`,
        // causing the identifier "c" within that expression to be looked up as I32.
        if let Some(init) = &v.initializer {
            let is_simple = matches!(
                &init.kind,
                axle_ast::ExpressionKind::IntLiteral(_)
                    | axle_ast::ExpressionKind::FloatLiteral(_)
                    | axle_ast::ExpressionKind::StringLiteral(_)
                    | axle_ast::ExpressionKind::CharLiteral(_)
                    | axle_ast::ExpressionKind::BoolLiteral(_)
                    | axle_ast::ExpressionKind::NullLiteral
                    | axle_ast::ExpressionKind::Identifier(_)
                    | axle_ast::ExpressionKind::ArrayInit(_)
            );
            if is_simple {
                self.type_map
                    .insert(NodeKey::new(init.span.start), symbol_type.clone());
            }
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
            symbol_type: symbol_type.clone(),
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
        expr_opt: &mut Option<axle_ast::Expression>,
        stmt_span: axle_ast::Span,
    ) -> SemanticResult<()> {
        if let Some(expr) = expr_opt {
            let expr_span = expr.span;
            let expr_type = self.infer_expr_type(expr)?;
            if let Some(return_type) = &self.current_function_return_type {
                if !TypeChecker::is_assignable(return_type, &expr_type) {
                    self.errors.push(SemanticError::return_type_mismatch(
                        return_type.to_string(),
                        expr_type.to_string(),
                        expr_span,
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
        condition: &mut axle_ast::Expression,
        then_block: &mut Block,
        else_block: &mut Option<Block>,
        else_if: &mut Option<Box<Statement>>,
    ) -> SemanticResult<()> {
        let cond_span = condition.span;
        let cond_type = self.infer_expr_type(condition)?;
        if cond_type != AxleType::Boolean {
            self.errors.push(SemanticError::new(
                crate::error::ErrorCode::E0001,
                "If condition must be bool",
                cond_span,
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
        init: &mut Option<Box<Statement>>,
        condition: &mut Option<axle_ast::Expression>,
        update: &mut Option<axle_ast::Expression>,
        body: &mut Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);

        if let Some(init_stmt) = init {
            self.check_statement(init_stmt)?;
        }

        if let Some(cond) = condition {
            let cond_span = cond.span;
            let cond_type = self.infer_expr_type(cond)?;
            if cond_type != AxleType::Boolean {
                self.errors.push(SemanticError::new(
                    crate::error::ErrorCode::E0001,
                    "For loop condition must be bool",
                    cond_span,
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
        condition: &mut axle_ast::Expression,
        body: &mut Block,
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
        body: &mut Block,
        condition: &mut axle_ast::Expression,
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
        condition: &mut axle_ast::Expression,
        loop_kind: &str,
    ) -> SemanticResult<()> {
        let cond_span = condition.span;
        let cond_type = self.infer_expr_type(condition)?;

        // Boolean and Inferred are both acceptable (Inferred = will be resolved later)
        if cond_type != AxleType::Boolean && cond_type != AxleType::Inferred {
            self.errors.push(SemanticError::type_mismatch(
                &format!("{} condition must be bool", loop_kind),
                cond_span,
            ));
        }
        Ok(())
    }

    /// Type-check a `for-of` or `for-in` loop.
    pub(crate) fn check_for_iter(
        &mut self,
        pattern: &axle_ast::pattern::ForPattern,
        iterable: &mut axle_ast::Expression,
        body: &mut Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);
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
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Handle nested declarations (functions, structs, etc. declared inside functions).
    fn check_nested_declaration(
        &mut self,
        decl: &mut axle_ast::DeclarationKind,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        match decl {
            axle_ast::DeclarationKind::Function(func) => {
                // Register the nested function in current scope
                let throws = func.throws.iter()
                    .filter_map(|t| match t {
                        AxleType::Named { name, .. } => Some(name.clone()),
                        _ => None,
                    })
                    .collect();
                let symbol = Symbol {
                    name: func.name.clone(),
                    kind: SymbolKind::Function {
                        params: func.params.iter().map(|p| p.param_type.clone()).collect(),
                        return_type: Box::new(func.return_type.clone()),
                        throws,
                        is_variadic: false,
                    },
                    symbol_type: AxleType::Function {
                        params: func.params.iter().map(|p| p.param_type.clone()).collect(),
                        return_type: Box::new(func.return_type.clone()),
                        is_async: func.is_async,
                        is_variadic: false,
                    },
                    span,
                    mutability: axle_ast::Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };

                if let Err(e) = self.symbol_table.define(symbol) {
                    self.errors.extend(e);
                }

                // Type-check the nested function body
                self.check_function_body(func, span)?;
                Ok(())
            }
            axle_ast::DeclarationKind::Struct(s) => {
                // Register nested struct with populated field information
                let fields = s.fields
                    .iter()
                    .map(|f| (f.name.clone(), f.field_type.clone()))
                    .collect();

                let symbol = Symbol {
                    name: s.name.clone(),
                    kind: SymbolKind::Struct { fields, implements: s.implements.clone() },
                    symbol_type: AxleType::Named {
                        name: s.name.clone(),
                        generic_args: vec![],
                    },
                    span,
                    mutability: axle_ast::Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };

                if let Err(e) = self.symbol_table.define(symbol) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            axle_ast::DeclarationKind::Class(c) => {
                // Register nested class with populated field and method information
                let mut fields = Vec::new();
                let mut methods = Vec::new();

                for member in &c.members {
                    match member {
                        axle_ast::ClassMember::Field(f) => {
                            fields.push((f.name.clone(), f.field_type.clone()));
                        }
                        axle_ast::ClassMember::Method(m) => {
                            methods.push(m.name.clone());
                        }
                        _ => {} // Constructor, Destructor handled separately
                    }
                }

                let interfaces: Vec<String> = c.interfaces.iter()
                    .filter_map(|t| match t {
                        AxleType::Named { name, .. } => Some(name.clone()),
                        _ => None,
                    })
                    .collect();
                let symbol = Symbol {
                    name: c.name.clone(),
                    kind: SymbolKind::Class {
                        fields,
                        methods,
                        base: c.base_class.as_ref().map(|t| t.to_string()),
                        interfaces,
                    },
                    symbol_type: AxleType::Named {
                        name: c.name.clone(),
                        generic_args: vec![],
                    },
                    span,
                    mutability: axle_ast::Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };

                if let Err(e) = self.symbol_table.define(symbol) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            // Other declarations in nested contexts not yet supported
            _ => Ok(()),
        }
    }
}

/// Check if a block contains a reachable return or implicit-return expression.
///
/// Returns `true` if:
/// - Any statement is an explicit `return`
/// - The last statement is an expression (implicit return)
/// - An if/else covers both branches with returns
///
/// This is a conservative check: we return `true` (no error) when unsure.
fn block_has_return(block: &Block) -> bool {
    let stmts = &block.statements;
    if stmts.is_empty() {
        return false;
    }
    // If any statement is a return, the block returns
    if stmts.iter().any(|s| matches!(s.kind, StatementKind::Return(_))) {
        return true;
    }
    // If the last statement is an expression, it may be an implicit return
    if matches!(stmts.last().map(|s| &s.kind), Some(StatementKind::Expression(_))) {
        return true;
    }
    // If the last statement is an if/else with returns in both branches, block returns
    if let Some(last) = stmts.last() {
        if let StatementKind::If { then_block, else_block: Some(else_block), .. } = &last.kind {
            if block_has_return(then_block) && block_has_return(else_block) {
                return true;
            }
        }
    }
    false
}

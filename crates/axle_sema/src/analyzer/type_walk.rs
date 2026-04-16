//! Pass 3: Type inference for expressions and statements.
//! Post-processing: Backfill identifier types from variable declarations into type_map.
//!
//! Walks the entire AST to infer and record types for expressions,
//! especially variable initializers that lack explicit type annotations.
//! Populates the type_map for codegen lookups.
//!
//! After all passes complete, the backfill step (complete_identifier_type_map) ensures
//! that all identifier usages have their types recorded in type_map so codegen can
//! find them by span without re-analyzing.

use crate::{NodeKey, ScopeKind, SemanticResult, Symbol, SymbolKind};
use axle_ast::{AxleType, Block, DeclarationKind, Expression, Mutability, Program, Span, Statement, StatementKind};
use std::collections::HashMap;

/// Pass 3 implementation: type inference AST walker.
impl crate::Analyzer {
    /// Walks the entire AST to infer and record types for expressions, especially
    /// variable initializers that lack explicit type annotations.
    pub(crate) fn infer_types(&mut self, program: &mut Program) -> SemanticResult<()> {
        for decl in &mut program.declarations {
            if let DeclarationKind::Function(func) = &mut decl.kind {
                self.infer_function_types(func)?;
            }
        }

        Ok(())
    }

    /// Infer types in a function body: walk all statements and infer expression types.
    fn infer_function_types(&mut self, func: &mut axle_ast::FunctionDecl) -> SemanticResult<()> {
        self.symbol_table.enter_function_scope(func.name.clone());

        // Register generic type params as TypeAlias so T/etc. are valid types within this function.
        // Mirrors what Pass 2 (check_function_body) does so both passes see the same scope.
        for gp in &func.generic_params {
            let gp_symbol = Symbol::new_declaration(
                gp.name.clone(),
                SymbolKind::TypeAlias {
                    target: Box::new(AxleType::Inferred),
                },
                AxleType::Named {
                    name: gp.name.clone(),
                    generic_args: vec![],
                },
                Span::dummy(),
            );
            self.symbol_table.define_if_absent(gp_symbol);
        }

        if let Err(e) = self.register_function_params_lenient(func) {
            self.errors.extend(e);
        }
        self.infer_block_types(&mut func.body)?;
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Infer types in all statements within a block.
    /// Block scopes are closed after statements are processed to maintain consistency with Pass 2.
    fn infer_block_types(&mut self, block: &mut Block) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Block);
        for stmt in &mut block.statements {
            self.infer_statement_types(stmt)?;
        }
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Infer types in a while loop.
    fn infer_while_loop(
        &mut self,
        condition: &mut Expression,
        body: &mut Block,
    ) -> SemanticResult<()> {
        // Infer condition type first (at parent scope level)
        if let Err(e) = self.infer_expr_type(condition) {
            self.errors.extend(e);
        }

        self.symbol_table.enter_scope(ScopeKind::Loop);
        let result = self.infer_block_types(body);
        self.symbol_table.exit_scope();
        result
    }

    /// Infer types in a do-while loop.
    fn infer_do_while_loop(
        &mut self,
        body: &mut Block,
        condition: &mut Expression,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);
        let result = self.infer_block_types(body);
        self.symbol_table.exit_scope();

        // Infer condition type after body (at parent scope level)
        if let Err(e) = self.infer_expr_type(condition) {
            self.errors.extend(e);
        }

        result
    }

    /// Infer types in an if statement with optional else/else-if branches.
    fn infer_if(
        &mut self,
        condition: &mut Expression,
        then_block: &mut Block,
        else_block: &mut Option<Block>,
        else_if: &mut Option<Box<Statement>>,
    ) -> SemanticResult<()> {
        // Infer condition type first
        if let Err(e) = self.infer_expr_type(condition) {
            self.errors.extend(e);
        }

        self.infer_block_types(then_block)?;
        if let Some(else_blk) = else_block {
            self.infer_block_types(else_blk)?;
        }
        if let Some(else_if_stmt) = else_if {
            self.infer_statement_types(else_if_stmt)?;
        }
        Ok(())
    }

    /// Infer types in a C-style for loop.
    fn infer_for_loop(
        &mut self,
        init: &mut Option<Box<Statement>>,
        condition: &mut Option<Expression>,
        update: &mut Option<Expression>,
        body: &mut Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);

        if let Some(init_stmt) = init {
            self.infer_statement_types(init_stmt)?;
        }

        if let Some(cond) = condition {
            if let Err(e) = self.infer_expr_type(cond) {
                self.errors.extend(e);
            }
        }

        if let Some(upd) = update {
            if let Err(e) = self.infer_expr_type(upd) {
                self.errors.extend(e);
            }
        }

        let result = self.infer_block_types(body);
        self.symbol_table.exit_scope();
        result
    }

    /// Infer types in a switch statement.
    fn infer_switch(
        &mut self,
        value: &mut Expression,
        cases: &mut [axle_ast::SwitchCase],
        default: &mut Option<Block>,
    ) -> SemanticResult<()> {
        // Infer switch value type
        if let Err(e) = self.infer_expr_type(value) {
            self.errors.extend(e);
        }

        for case in cases {
            self.infer_block_types(&mut case.body)?;
        }
        if let Some(default_block) = default {
            self.infer_block_types(default_block)?;
        }
        Ok(())
    }

    /// Infer types for a for-of or for-in loop.
    /// Registers loop variables into scope to match pass 2 behavior.
    fn infer_for_iter(
        &mut self,
        pattern: &axle_ast::pattern::ForPattern,
        iterable: &mut axle_ast::Expression,
        body: &mut Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);

        // Infer iterable and element type
        let iterable_span = iterable.span;
        let iterable_type = self.infer_expr_type(iterable)?;

        // Extract element type from iterable (shared with type_check.rs)
        let element_type = self.infer_iter_element_type(iterable, iterable_type)?;

        // Register loop variables (same as check_for_iter)
        match pattern {
            axle_ast::pattern::ForPattern::Identifier(name) => {
                self.symbol_table.define_if_absent(Symbol {
                    name: name.clone(),
                    kind: SymbolKind::Variable,
                    symbol_type: element_type,
                    span: iterable_span,
                    mutability: Mutability::Mutable,
                    is_shared: false,
                    is_initialized: true,
                });
            }
            axle_ast::pattern::ForPattern::Destructure(names) => {
                for name in names {
                    self.symbol_table.define_if_absent(Symbol {
                        name: name.clone(),
                        kind: SymbolKind::Variable,
                        symbol_type: element_type.clone(),
                        span: iterable_span,
                        mutability: Mutability::Mutable,
                        is_shared: false,
                        is_initialized: true,
                    });
                }
            }
        }

        let result = self.infer_block_types(body);
        // Loop scope is closed (unlike block scope) because loop variables are strictly loop-scoped
        self.symbol_table.exit_scope();
        result
    }

    /// Dispatch a single statement to its type inference handler.
    ///
    /// Error handling policy: Sub-expression errors are accumulated (continue, report all),
    /// but block/control-flow errors propagate immediately to fail fast on structural issues.
    fn infer_statement_types(&mut self, stmt: &mut Statement) -> SemanticResult<()> {
        let stmt_span = stmt.span;
        match &mut stmt.kind {
            StatementKind::VariableDecl(v) => {
                // Register variable in Pass 3's scope if not already defined.
                // This is necessary because Pass 3 creates separate scope instances from Pass 2.
                if self.symbol_table.lookup_in_current_scope(&v.name).is_none() {
                    let mut var_type = if let Some(declared_type) = &v.var_type {
                        declared_type.clone()
                    } else {
                        axle_ast::AxleType::Inferred
                    };

                    // Infer or validate initializer type
                    if let Some(initializer) = &mut v.initializer {
                        let init_type = self.infer_expr_type(initializer)?;

                        if var_type == axle_ast::AxleType::Inferred {
                            // For auto variables, use inferred type
                            var_type = init_type;
                        } else {
                            // For declared types, apply class/pointer coercion if needed
                            // (matching Pass 2's logic in resolve_variable_type)
                            match (&var_type, &init_type) {
                                (axle_ast::AxleType::Named { name: declared_name, .. },
                                 axle_ast::AxleType::Pointer(ptr_inner)) => {
                                    if let axle_ast::AxleType::Named { name: init_name, .. } = ptr_inner.as_ref() {
                                        if declared_name == init_name {
                                            // Class/pointer coercion: use pointer type for runtime representation
                                            var_type = init_type;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }

                    // Record in type_map for codegen lookups
                    self.record_variable_in_type_map(v, &var_type);

                    let symbol = crate::Symbol {
                        name: v.name.clone(),
                        kind: crate::SymbolKind::Variable,
                        symbol_type: var_type,
                        span: v.span,
                        mutability: v.mutability.clone(),
                        is_shared: v.is_shared,
                        is_initialized: v.initializer.is_some(),
                    };
                    if let Err(e) = self.symbol_table.define(symbol) {
                        self.errors.extend(e);
                    }
                } else {
                    // Variable already defined in Pass 2, but we need to record it in the type_map
                    // for Pass 3 (which has separate scope instances from Pass 2)
                    if let Some(symbol) = self.symbol_table.lookup(&v.name) {
                        self.record_variable_in_type_map(v, &symbol.symbol_type);
                    }

                    // Infer initializer type for type checking
                    if let Some(initializer) = &mut v.initializer {
                        if let Err(e) = self.infer_expr_type(initializer) {
                            self.errors.extend(e);
                        }
                    }
                }
                Ok(())
            }
            StatementKind::Block(block) => self.infer_block_types(block),
            StatementKind::Expression(expr) => {
                if let Err(e) = self.infer_expr_type_no_record(expr) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            StatementKind::Return(expr_opt) => {
                if let Some(expr) = expr_opt {
                    if let Err(e) = self.infer_expr_type_no_record(expr) {
                        self.errors.extend(e);
                    }
                }
                Ok(())
            }
            StatementKind::Throw(expr) => {
                self.in_throw_context = true;
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
                self.in_throw_context = false;
                Ok(())
            }
            // Nested blocks and loops: recurse into their bodies and conditions to infer types within
            StatementKind::While { condition, body } => {
                self.infer_while_loop(condition, body)
            }
            StatementKind::DoWhile { body, condition } => {
                self.infer_do_while_loop(body, condition)
            }
            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            } => self.infer_if(condition, then_block, else_block, else_if),
            StatementKind::ForLoop {
                init,
                condition,
                update,
                body,
            } => self.infer_for_loop(init, condition, update, body),
            StatementKind::ForOf { pattern, iterable, body }
            | StatementKind::ForIn { pattern, iterable, body } => {
                self.infer_for_iter(pattern, iterable, body)
            }
            StatementKind::Switch { value, cases, default } => {
                self.infer_switch(value, cases, default)
            }
            StatementKind::Declaration(decl) => {
                // Handle nested declarations (functions, structs, etc. in function bodies)
                match &mut decl.kind {
                    axle_ast::DeclarationKind::Function(func) => {
                        // Register nested function in current scope
                        let throws = func.throws.iter()
                            .filter_map(|t| match t {
                                axle_ast::AxleType::Named { name, .. } => Some(name.clone()),
                                _ => None,
                            })
                            .collect();
                        let symbol = crate::Symbol {
                            name: func.name.clone(),
                            kind: crate::SymbolKind::Function {
                                params: func.params.iter().map(|p| p.param_type.clone()).collect(),
                                return_type: Box::new(func.return_type.clone()),
                                throws,
                                is_variadic: false,
                            },
                            symbol_type: axle_ast::AxleType::Function {
                                params: func.params.iter().map(|p| p.param_type.clone()).collect(),
                                return_type: Box::new(func.return_type.clone()),
                                is_async: func.is_async,
                                is_variadic: false,
                            },
                            span: stmt_span,
                            mutability: axle_ast::Mutability::Const,
                            is_shared: false,
                            is_initialized: true,
                        };

                        if let Err(e) = self.symbol_table.define(symbol) {
                            self.errors.extend(e);
                        }

                        // Infer types in the nested function body
                        self.symbol_table.enter_function_scope(func.name.clone());

                        // Register function parameters in the nested scope
                        for param in &func.params {
                            let symbol = crate::Symbol {
                                name: param.name.clone(),
                                kind: crate::SymbolKind::Parameter,
                                symbol_type: param.param_type.clone(),
                                span: param.span,
                                mutability: axle_ast::Mutability::Const,
                                is_shared: false,
                                is_initialized: true,
                            };
                            if let Err(e) = self.symbol_table.define(symbol) {
                                self.errors.extend(e);
                            }
                        }

                        for stmt in &mut func.body.statements {
                            self.infer_statement_types(stmt)?;
                        }
                        self.symbol_table.exit_scope();
                        Ok(())
                    }
                    axle_ast::DeclarationKind::Struct(s) => {
                        // Register nested struct with populated field information
                        let fields = s.fields
                            .iter()
                            .map(|f| (f.name.clone(), f.field_type.clone()))
                            .collect();

                        let symbol = crate::Symbol {
                            name: s.name.clone(),
                            kind: crate::SymbolKind::Struct { fields, implements: s.implements.clone() },
                            symbol_type: axle_ast::AxleType::Named {
                                name: s.name.clone(),
                                generic_args: vec![],
                            },
                            span: stmt_span,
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
                                axle_ast::AxleType::Named { name, .. } => Some(name.clone()),
                                _ => None,
                            })
                            .collect();
                        let symbol = crate::Symbol {
                            name: c.name.clone(),
                            kind: crate::SymbolKind::Class {
                                fields,
                                methods,
                                base: c.base_class.as_ref().map(|t| t.to_string()),
                                interfaces,
                            },
                            symbol_type: axle_ast::AxleType::Named {
                                name: c.name.clone(),
                                generic_args: vec![],
                            },
                            span: stmt_span,
                            mutability: axle_ast::Mutability::Const,
                            is_shared: false,
                            is_initialized: true,
                        };

                        if let Err(e) = self.symbol_table.define(symbol) {
                            self.errors.extend(e);
                        }
                        Ok(())
                    }
                    // Other declarations not yet supported
                    _ => Ok(()),
                }
            }
            StatementKind::TryCatch { try_block, catches } => {
                self.infer_block_types(try_block)?;
                for catch_clause in catches {
                    self.symbol_table.enter_scope(crate::ScopeKind::Block);
                    let catch_symbol = crate::Symbol {
                        name: catch_clause.variable_name.clone(),
                        kind: crate::SymbolKind::Variable,
                        symbol_type: catch_clause.exception_type.clone(),
                        span: catch_clause.span,
                        mutability: axle_ast::Mutability::Mutable,
                        is_shared: false,
                        is_initialized: true,
                    };
                    if let Err(e) = self.symbol_table.define(catch_symbol) {
                        self.errors.extend(e);
                    }
                    for stmt in &mut catch_clause.body.statements {
                        self.infer_statement_types(stmt)?;
                    }
                    self.symbol_table.exit_scope();
                }
                Ok(())
            }
            StatementKind::TryResources { resources: _, body } => {
                self.infer_block_types(body)?;
                Ok(())
            }
            StatementKind::Synchronized { lock, body } => {
                if let Some(lock_expr) = lock {
                    if let Err(e) = self.infer_expr_type(lock_expr) {
                        self.errors.extend(e);
                    }
                }
                self.infer_block_types(body)?;
                Ok(())
            }
            StatementKind::Defer(stmt) => self.infer_statement_types(stmt),
            StatementKind::Free(expr) => {
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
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
            StatementKind::Break => {
                // Break is valid only in loops, but type-wise it doesn't produce an error here.
                // Loop context validation is handled elsewhere.
                Ok(())
            }
            StatementKind::Continue => {
                // Continue is valid only in loops, but type-wise it doesn't produce an error here.
                // Loop context validation is handled elsewhere.
                Ok(())
            }
        }
    }

    /// Populate type_map + resolved_type for identifier usages so codegen can
    /// find them without re-analyzing. Also ensures `Expression.resolved_type`
    /// is populated on identifier nodes that sema didn't annotate earlier.
    pub(crate) fn complete_identifier_type_map(&mut self, program: &mut Program) {
        for decl in &mut program.declarations {
            if let axle_ast::DeclarationKind::Function(func) = &mut decl.kind {
                // Collect all variable declarations in this function
                let mut var_types: HashMap<String, AxleType> = HashMap::new();
                self.collect_variables_from_function(func, &mut var_types);

                // Now walk the function and record types for identifier usages
                self.walk_function_for_identifiers(func, &var_types);
            }
        }
    }

    /// Collect all variable declarations in a function into a map of name -> type
    fn collect_variables_from_function(&self, func: &axle_ast::FunctionDecl, var_types: &mut HashMap<String, AxleType>) {
        // Add function parameters
        for param in &func.params {
            var_types.insert(param.name.clone(), param.param_type.clone());
        }

        // Walk the function body to collect variable declarations
        // Use the type_map that was already populated by Pass 3
        self.collect_variables_from_block(&func.body, var_types);
    }

    /// Recursively collect variable declarations from a block
    fn collect_variables_from_block(&self, block: &axle_ast::Block, var_types: &mut HashMap<String, AxleType>) {
        for stmt in &block.statements {
            self.collect_variables_from_statement(stmt, var_types);
        }
    }

    /// Recursively collect variable declarations from a statement
    fn collect_variables_from_statement(&self, stmt: &axle_ast::Statement, var_types: &mut HashMap<String, AxleType>) {
        match &stmt.kind {
            axle_ast::StatementKind::VariableDecl(v) => {
                // Try to look up the variable's type from the type_map (populated by Pass 3)
                let key = NodeKey::new(v.span.start);
                if let Some(ty) = self.type_map.get(&key) {
                    var_types.insert(v.name.clone(), ty.clone());
                } else if let Some(declared_type) = &v.var_type {
                    // Fallback: use the declared type if available
                    var_types.insert(v.name.clone(), declared_type.clone());
                }
            }
            axle_ast::StatementKind::Block(block) => {
                self.collect_variables_from_block(block, var_types);
            }
            axle_ast::StatementKind::If { then_block, else_block, else_if, .. } => {
                self.collect_variables_from_block(then_block, var_types);
                if let Some(else_blk) = else_block {
                    self.collect_variables_from_block(else_blk, var_types);
                }
                if let Some(else_if_stmt) = else_if {
                    self.collect_variables_from_statement(else_if_stmt, var_types);
                }
            }
            axle_ast::StatementKind::While { body, .. } => {
                self.collect_variables_from_block(body, var_types);
            }
            axle_ast::StatementKind::DoWhile { body, .. } => {
                self.collect_variables_from_block(body, var_types);
            }
            axle_ast::StatementKind::ForLoop { init, body, .. } => {
                if let Some(init_stmt) = init {
                    self.collect_variables_from_statement(init_stmt, var_types);
                }
                self.collect_variables_from_block(body, var_types);
            }
            axle_ast::StatementKind::ForOf { body, .. } | axle_ast::StatementKind::ForIn { body, .. } => {
                self.collect_variables_from_block(body, var_types);
            }
            axle_ast::StatementKind::Switch { cases, default, .. } => {
                for case in cases {
                    self.collect_variables_from_block(&case.body, var_types);
                }
                if let Some(default_block) = default {
                    self.collect_variables_from_block(default_block, var_types);
                }
            }
            _ => {}
        }
    }

    /// Walk a function and record types for all identifier expressions.
    fn walk_function_for_identifiers(&mut self, func: &mut axle_ast::FunctionDecl, var_types: &HashMap<String, AxleType>) {
        self.walk_block_for_identifiers(&mut func.body, var_types);
    }

    /// Walk a block and record types for all identifier expressions.
    fn walk_block_for_identifiers(&mut self, block: &mut axle_ast::Block, var_types: &HashMap<String, AxleType>) {
        for stmt in &mut block.statements {
            self.walk_statement_for_identifiers(stmt, var_types);
        }
    }

    /// Walk a statement and record types for all identifier expressions.
    fn walk_statement_for_identifiers(&mut self, stmt: &mut axle_ast::Statement, var_types: &HashMap<String, AxleType>) {
        match &mut stmt.kind {
            axle_ast::StatementKind::VariableDecl(v) => {
                if let Some(init) = &mut v.initializer {
                    self.walk_expression_for_identifiers(init, var_types);
                }
            }
            axle_ast::StatementKind::Expression(expr) => {
                self.walk_expression_for_identifiers(expr, var_types);
            }
            axle_ast::StatementKind::Return(Some(expr)) => {
                self.walk_expression_for_identifiers(expr, var_types);
            }
            axle_ast::StatementKind::Block(block) => {
                self.walk_block_for_identifiers(block, var_types);
            }
            axle_ast::StatementKind::If { condition, then_block, else_block, else_if } => {
                self.walk_expression_for_identifiers(condition, var_types);
                self.walk_block_for_identifiers(then_block, var_types);
                if let Some(else_blk) = else_block {
                    self.walk_block_for_identifiers(else_blk, var_types);
                }
                if let Some(else_if_stmt) = else_if {
                    self.walk_statement_for_identifiers(else_if_stmt, var_types);
                }
            }
            axle_ast::StatementKind::While { condition, body } => {
                self.walk_expression_for_identifiers(condition, var_types);
                self.walk_block_for_identifiers(body, var_types);
            }
            axle_ast::StatementKind::DoWhile { body, condition } => {
                self.walk_block_for_identifiers(body, var_types);
                self.walk_expression_for_identifiers(condition, var_types);
            }
            axle_ast::StatementKind::ForLoop { init, condition, update, body } => {
                if let Some(init_stmt) = init {
                    self.walk_statement_for_identifiers(init_stmt, var_types);
                }
                if let Some(cond) = condition {
                    self.walk_expression_for_identifiers(cond, var_types);
                }
                if let Some(upd) = update {
                    self.walk_expression_for_identifiers(upd, var_types);
                }
                self.walk_block_for_identifiers(body, var_types);
            }
            axle_ast::StatementKind::ForOf { pattern: _, iterable, body }
            | axle_ast::StatementKind::ForIn { pattern: _, iterable, body } => {
                self.walk_expression_for_identifiers(iterable, var_types);
                self.walk_block_for_identifiers(body, var_types);
            }
            axle_ast::StatementKind::Switch { value, cases, default } => {
                self.walk_expression_for_identifiers(value, var_types);
                for case in cases {
                    self.walk_block_for_identifiers(&mut case.body, var_types);
                }
                if let Some(default_block) = default {
                    self.walk_block_for_identifiers(default_block, var_types);
                }
            }
            _ => {}
        }
    }

    /// Walk an expression and record types for all identifier expressions.
    ///
    /// Writes both `expr.resolved_type` (primary source of truth) and the legacy
    /// span-keyed type_map (to be removed in Phase F) when a matching var_type
    /// binding is found.
    fn walk_expression_for_identifiers(&mut self, expr: &mut axle_ast::Expression, var_types: &HashMap<String, AxleType>) {
        // For identifiers, check if they're known variables and record their type
        if let axle_ast::ExpressionKind::Identifier(name) = &expr.kind {
            if let Some(ty) = var_types.get(name) {
                let key = crate::NodeKey::new(expr.span.start);
                self.type_map.insert(key, ty.clone());
                // Also strengthen resolved_type if sema hadn't already set it
                // to something more specific.
                if expr.resolved_type.is_none()
                    || matches!(expr.resolved_type, Some(AxleType::Inferred))
                {
                    expr.resolved_type = Some(ty.clone());
                }
            }
        }

        // Recurse into sub-expressions
        match &mut expr.kind {
            axle_ast::ExpressionKind::FunctionCall { callee, args, .. } => {
                self.walk_expression_for_identifiers(callee, var_types);
                for arg in args {
                    self.walk_expression_for_identifiers(arg, var_types);
                }
            }
            axle_ast::ExpressionKind::MethodCall { object, args, .. } => {
                self.walk_expression_for_identifiers(object, var_types);
                for arg in args {
                    self.walk_expression_for_identifiers(arg, var_types);
                }
            }
            axle_ast::ExpressionKind::Binary { left, op: _, right } => {
                self.walk_expression_for_identifiers(left, var_types);
                self.walk_expression_for_identifiers(right, var_types);
            }
            axle_ast::ExpressionKind::Unary { op: _, operand } => {
                self.walk_expression_for_identifiers(operand, var_types);
            }
            axle_ast::ExpressionKind::IndexAccess { object, index } => {
                self.walk_expression_for_identifiers(object, var_types);
                self.walk_expression_for_identifiers(index, var_types);
            }
            axle_ast::ExpressionKind::FieldAccess { object, field: _ } => {
                self.walk_expression_for_identifiers(object, var_types);
            }
            axle_ast::ExpressionKind::SafeFieldAccess { object, field: _ } => {
                self.walk_expression_for_identifiers(object, var_types);
            }
            axle_ast::ExpressionKind::Cast { expr: inner, target_type: _ } => {
                self.walk_expression_for_identifiers(inner, var_types);
            }
            axle_ast::ExpressionKind::TypeCheck { expr: inner, check_type: _ } => {
                self.walk_expression_for_identifiers(inner, var_types);
            }
            axle_ast::ExpressionKind::ArrayInit(elements) => {
                for elem in elements {
                    self.walk_expression_for_identifiers(elem, var_types);
                }
            }
            _ => {}
        }
    }
}

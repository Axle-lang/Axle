//! Pass 3: Type inference for expressions and statements.
//!
//! Walks the entire AST to infer and record types for expressions,
//! especially variable initializers that lack explicit type annotations.
//! Populates the type_map for codegen lookups.

use crate::{ScopeKind, SemanticResult, Symbol, SymbolKind};
use axle_ast::{Block, DeclarationKind, Expression, Mutability, Program, Statement, StatementKind};

/// Pass 3 implementation: type inference AST walker.
impl crate::Analyzer {
    /// Walks the entire AST to infer and record types for expressions, especially
    /// variable initializers that lack explicit type annotations.
    pub(crate) fn infer_types(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                self.infer_function_types(func)?;
            }
        }

        Ok(())
    }

    /// Infer types in a function body: walk all statements and infer expression types.
    fn infer_function_types(&mut self, func: &axle_ast::FunctionDecl) -> SemanticResult<()> {
        self.symbol_table.enter_function_scope(func.name.clone());
        if let Err(e) = self.register_function_params_lenient(func) {
            self.errors.extend(e);
        }
        self.infer_block_types(&func.body)?;
        // NOTE: Do NOT exit function scope - scopes remain open for codegen
        Ok(())
    }

    /// Infer types in all statements within a block.
    /// Block scopes are closed after statements are processed to maintain consistency with Pass 2.
    fn infer_block_types(&mut self, block: &Block) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Block);
        for stmt in &block.statements {
            self.infer_statement_types(stmt)?;
        }
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Infer types in a while loop.
    fn infer_while_loop(
        &mut self,
        condition: &Expression,
        body: &Block,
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
        body: &Block,
        condition: &Expression,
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
        condition: &Expression,
        then_block: &Block,
        else_block: &Option<Block>,
        else_if: &Option<Box<Statement>>,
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
        init: &Option<Box<Statement>>,
        condition: &Option<Expression>,
        update: &Option<Expression>,
        body: &Block,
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
        value: &Expression,
        cases: &[axle_ast::SwitchCase],
        default: &Option<Block>,
    ) -> SemanticResult<()> {
        // Infer switch value type
        if let Err(e) = self.infer_expr_type(value) {
            self.errors.extend(e);
        }

        for case in cases {
            self.infer_block_types(&case.body)?;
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
        iterable: &axle_ast::Expression,
        body: &Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);

        // Infer iterable and element type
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
                    span: iterable.span,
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
                        span: iterable.span,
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
    fn infer_statement_types(&mut self, stmt: &Statement) -> SemanticResult<()> {
        match &stmt.kind {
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
                    if let Some(initializer) = &v.initializer {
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
                    // Variable already defined, just infer initializer type
                    if let Some(initializer) = &v.initializer {
                        if let Err(e) = self.infer_expr_type(initializer) {
                            self.errors.extend(e);
                        }
                    }
                }
                Ok(())
            }
            StatementKind::Block(block) => self.infer_block_types(block),
            StatementKind::Expression(expr) => {
                if let Err(e) = self.check_expr_type_errors(expr) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            StatementKind::Return(expr_opt) => {
                if let Some(expr) = expr_opt {
                    if let Err(e) = self.check_expr_type_errors(expr) {
                        self.errors.extend(e);
                    }
                }
                Ok(())
            }
            StatementKind::Throw(expr) => {
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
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
            StatementKind::Match { .. }
            | StatementKind::TryCatch { .. }
            | StatementKind::TryResources { .. }
            | StatementKind::Synchronized { .. } => {
                // Complex structures: recursion into blocks requires better pattern matching
                // For now, these are deferred to phase 05 when full CFG is available
                Ok(())
            }
            // All other statements: no recursion needed
            _ => Ok(()),
        }
    }
}

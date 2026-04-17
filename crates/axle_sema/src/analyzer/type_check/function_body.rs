//! Type-check a function body: open a named scope, bind parameters
//! and generic type params, walk the body, and verify a reachable
//! return.

use super::terminators::block_has_return;
use crate::{ScopeKind, SemanticError, SemanticResult, Symbol, SymbolKind};
use axle_ast::{AxleType, Block};

impl crate::Analyzer {
    pub(super) fn check_function_body(&mut self, func: &mut axle_ast::FunctionDecl, decl_span: axle_ast::Span) -> SemanticResult<()> {
        self.push_function_ctx(func.return_type.clone());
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
        self.check_unique_param_names(func);
        self.register_function_params(func);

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
        self.pop_function_ctx();
        Ok(())
    }

    /// Check all statements in a block inside a new block scope.
    pub(crate) fn check_block(&mut self, block: &mut Block) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Block);
        for stmt in &mut block.statements {
            self.check_statement(stmt)?;
        }
        self.symbol_table.exit_scope();
        Ok(())
    }
}

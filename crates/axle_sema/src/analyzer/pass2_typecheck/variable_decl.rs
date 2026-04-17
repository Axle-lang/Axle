//! Local variable declaration type-check + type resolution helper.

use crate::{SemanticError, SemanticResult, Symbol, SymbolKind, TypeChecker};
use axle_ast::{AxleType, Mutability};

impl crate::Analyzer {
    /// Type-check a local variable declaration.
    ///
    /// Validates that the initializer type is compatible with the declared type
    /// (if present), then registers the variable in the current scope.
    pub(super) fn check_variable_decl_stmt(
        &mut self,
        v: &mut axle_ast::VariableDecl,
        stmt_span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let symbol_type = self.resolve_variable_type(v)?;
        self.define_variable_symbol(v, symbol_type, stmt_span)
    }

    /// Resolve the type of a variable declaration: explicit type or inferred from initializer.
    pub(super) fn resolve_variable_type(&mut self, v: &mut axle_ast::VariableDecl) -> SemanticResult<AxleType> {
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

}

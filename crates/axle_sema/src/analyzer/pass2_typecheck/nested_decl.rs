//! Type-check nested declarations inside a function body
//! (`fn`, `struct`, `class`, etc. appearing mid-block).

use crate::{SemanticError, SemanticResult, Symbol, SymbolKind};
use axle_ast::{AxleType, DeclarationKind, Mutability};

impl crate::Analyzer {
    pub(super) fn check_nested_declaration(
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

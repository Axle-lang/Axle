//! Pass 1: Declaration collection into symbol table.
//!
//! Gathers all top-level declarations (functions, structs, classes, interfaces, enums,
//! type aliases, imports, and global variables) and registers them in the symbol table.
//!
//! Import-specific logic is delegated to the `imports` module.

use crate::{
    SemanticResult, Symbol, SymbolKind,
};
use axle_ast::{AxleType, Declaration, DeclarationKind, Program};

/// Pass 1 implementation: collect all top-level declarations.
impl crate::Analyzer {
    /// Pass 1: collect all top-level declarations into the global symbol table.
    ///
    /// Errors from individual declarations are accumulated into `self.errors`
    /// so a single pass reports every duplicate, undefined reference, or
    /// malformed declaration rather than stopping at the first.
    pub(crate) fn collect_declarations(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let Err(errs) = self.collect_declaration(decl) {
                self.errors.extend(errs);
            }
        }
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(std::mem::take(&mut self.errors))
        }
    }

    /// Dispatch a single top-level declaration to the appropriate collector.
    fn collect_declaration(&mut self, decl: &Declaration) -> SemanticResult<()> {
        match &decl.kind {
            DeclarationKind::Function(func) => self.collect_function(func, decl.span),
            DeclarationKind::Struct(s) => self.collect_struct(s, decl.span),
            DeclarationKind::Class(c) => self.collect_class(c, decl.span),
            DeclarationKind::Interface(i) => self.collect_interface(i, decl.span),
            DeclarationKind::Enum(e) => self.collect_enum(e, decl.span),
            DeclarationKind::TypeAlias(ta) => self.collect_type_alias(ta, decl.span),
            DeclarationKind::Import(imp) => self.collect_import(imp, decl.span),
            DeclarationKind::Variable(v) => self.collect_global_variable(v, decl.span),
            DeclarationKind::ImplBlock(_) => {
                // Impl blocks are handled separately during codegen
                // They don't introduce new symbols; they attach methods to existing types
                Ok(())
            }
            DeclarationKind::ExportList(_) => {
                // Export lists are a module-level annotation; they don't
                // introduce new symbols into the local scope.
                Ok(())
            }
        }
    }

    fn collect_function(
        &mut self,
        func: &axle_ast::FunctionDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        // Duplicate-parameter-name check — ported from legacy
        // `Analyzer::check_unique_param_names` (audit V4 §18 G.6.5).
        // Walks `func.params` once, emits one E0001 per collision.
        let mut seen: std::collections::HashSet<&str> =
            std::collections::HashSet::with_capacity(func.params.len());
        for p in &func.params {
            if !seen.insert(p.name.as_str()) {
                self.errors.push(crate::SemanticError::new(
                    crate::error::ErrorCode::E0001,
                    format!("Duplicate parameter name '{}'", p.name),
                    p.span,
                ));
            }
        }

        // Extract exception type names from the `throws` clause.
        let throws: Vec<String> = func
            .throws
            .iter()
            .filter_map(|t| {
                if let AxleType::Named { name, .. } = t {
                    Some(name.clone())
                } else {
                    None
                }
            })
            .collect();

        let symbol = Symbol::new_declaration(
            func.name.clone(),
            SymbolKind::Function {
                params: func.params.iter().map(|p| p.param_type.clone()).collect(),
                return_type: Box::new(func.return_type.clone()),
                throws,
                is_variadic: false,  // User-defined functions don't support variadic args yet
            },
            AxleType::Void,
            span,
        );
        self.symbol_table.define(symbol)
    }

    fn collect_struct(
        &mut self,
        s: &axle_ast::StructDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let fields = s
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.field_type.clone()))
            .collect();
        let symbol = Symbol::new_declaration(
            s.name.clone(),
            SymbolKind::Struct { fields, implements: s.implements.clone() },
            AxleType::Named {
                name: s.name.clone(),
                generic_args: vec![],
            },
            span,
        );
        self.symbol_table.define(symbol)
    }

    fn collect_class(
        &mut self,
        c: &axle_ast::ClassDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let (fields, methods) =
            c.members
                .iter()
                .fold((Vec::new(), Vec::new()), |(mut fields, mut methods), m| {
                    match m {
                        axle_ast::ClassMember::Field(f) => {
                            fields.push((f.name.clone(), f.field_type.clone()));
                        }
                        axle_ast::ClassMember::Method(f) => {
                            methods.push(f.name.clone());
                        }
                        axle_ast::ClassMember::Constructor(_)
                        | axle_ast::ClassMember::Destructor(_) => {
                            // Constructors and destructors are not tracked in the symbol table
                        }
                    }
                    (fields, methods)
                });
        let interfaces: Vec<String> = c.interfaces.iter()
            .filter_map(|t| match t {
                AxleType::Named { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let symbol = Symbol::new_declaration(
            c.name.clone(),
            SymbolKind::Class {
                fields,
                methods,
                base: c.base_class.as_ref().map(|t| t.to_string()),
                interfaces,
            },
            AxleType::Named {
                name: c.name.clone(),
                generic_args: vec![],
            },
            span,
        );
        self.symbol_table.define(symbol)
    }

    fn collect_interface(
        &mut self,
        i: &axle_ast::InterfaceDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let methods = i
            .methods
            .iter()
            .map(|m| {
                (
                    m.name.clone(),
                    m.params.iter().map(|p| p.param_type.clone()).collect(),
                    m.return_type.clone(),
                )
            })
            .collect();
        let symbol = Symbol::new_declaration(
            i.name.clone(),
            SymbolKind::Interface { methods },
            AxleType::Named {
                name: i.name.clone(),
                generic_args: vec![],
            },
            span,
        );
        self.symbol_table.define(symbol)
    }

    fn collect_enum(&mut self, e: &axle_ast::EnumDecl, span: axle_ast::Span) -> SemanticResult<()> {
        let variants = e.variants.iter().map(|v| v.name.clone()).collect();
        let symbol = Symbol::new_declaration(
            e.name.clone(),
            SymbolKind::Enum { variants },
            AxleType::Named {
                name: e.name.clone(),
                generic_args: vec![],
            },
            span,
        );
        self.symbol_table.define(symbol)
    }

    fn collect_type_alias(
        &mut self,
        ta: &axle_ast::TypeAliasDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let symbol = Symbol::new_declaration(
            ta.name.clone(),
            SymbolKind::TypeAlias {
                target: Box::new(ta.target.clone()),
            },
            ta.target.clone(),
            span,
        );
        self.symbol_table.define(symbol)
    }


    fn collect_global_variable(
        &mut self,
        v: &axle_ast::VariableDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let symbol_type = v.var_type.clone().unwrap_or(AxleType::Inferred);
        let symbol = Symbol {
            name: v.name.clone(),
            kind: SymbolKind::Variable,
            symbol_type,
            span,
            mutability: v.mutability.clone(),
            is_shared: v.is_shared,
            is_initialized: v.initializer.is_some(),
        };
        self.symbol_table.define(symbol)
    }
}

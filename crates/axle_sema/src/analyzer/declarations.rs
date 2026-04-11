//! Pass 1: Declaration collection into symbol table.
//!
//! Gathers all top-level declarations (functions, structs, classes, interfaces, enums,
//! type aliases, imports, and global variables) and registers them in the symbol table.

use crate::stdlib_loader::StdlibLoader;
use crate::{
    stdlib_loader::{StdlibDecl, StdlibDeclKind},
    SemanticResult, Symbol, SymbolKind,
};
use axle_ast::{AxleType, Declaration, DeclarationKind, Mutability, Program};
use once_cell::sync::Lazy;
use std::collections::HashMap;

/// Lazy-loaded stdlib declarations (cached after first load).
pub(crate) static STDLIB_CACHE: Lazy<HashMap<String, Vec<StdlibDecl>>> = Lazy::new(|| {
    let mut cache = HashMap::new();
    let mut loader = StdlibLoader::new();

    // Load all known stdlib modules once at first access
    let stdlib_modules = ["std/io", "std/concurrent", "std/collections"];
    for module in &stdlib_modules {
        if let Ok(program) = loader.load_module(module) {
            let decls = StdlibLoader::extract_declarations(program);
            cache.insert(module.to_string(), decls);
        }
    }
    cache
});

/// Get stdlib declarations for a module (cached).
pub(crate) fn get_stdlib_declarations(module: &str) -> Option<Vec<StdlibDecl>> {
    STDLIB_CACHE.get(module).cloned()
}

/// Pass 1 implementation: collect all top-level declarations.
impl crate::Analyzer {
    /// Pass 1: collect all top-level declarations into the global symbol table.
    pub(crate) fn collect_declarations(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            self.collect_declaration(decl)?;
        }
        Ok(())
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

        let symbol = Symbol {
            name: func.name.clone(),
            kind: SymbolKind::Function {
                params: func.params.iter().map(|p| p.param_type.clone()).collect(),
                return_type: Box::new(func.return_type.clone()),
                throws,
            },
            symbol_type: AxleType::Void,
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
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
        let symbol = Symbol {
            name: s.name.clone(),
            kind: SymbolKind::Struct { fields },
            symbol_type: AxleType::Named {
                name: s.name.clone(),
                generic_args: vec![],
            },
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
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
        let symbol = Symbol {
            name: c.name.clone(),
            kind: SymbolKind::Class {
                fields,
                methods,
                base: c.base_class.clone(),
            },
            symbol_type: AxleType::Named {
                name: c.name.clone(),
                generic_args: vec![],
            },
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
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
        let symbol = Symbol {
            name: i.name.clone(),
            kind: SymbolKind::Interface { methods },
            symbol_type: AxleType::Named {
                name: i.name.clone(),
                generic_args: vec![],
            },
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        self.symbol_table.define(symbol)
    }

    fn collect_enum(&mut self, e: &axle_ast::EnumDecl, span: axle_ast::Span) -> SemanticResult<()> {
        let variants = e.variants.iter().map(|v| v.name.clone()).collect();
        let symbol = Symbol {
            name: e.name.clone(),
            kind: SymbolKind::Enum { variants },
            symbol_type: AxleType::Named {
                name: e.name.clone(),
                generic_args: vec![],
            },
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        self.symbol_table.define(symbol)
    }

    fn collect_type_alias(
        &mut self,
        ta: &axle_ast::TypeAliasDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let symbol = Symbol {
            name: ta.name.clone(),
            kind: SymbolKind::TypeAlias {
                target: Box::new(ta.target.clone()),
            },
            symbol_type: ta.target.clone(),
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        self.symbol_table.define(symbol)
    }

    fn collect_import(
        &mut self,
        imp: &axle_ast::ImportDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        // Check if this is a stdlib import (source starts with "std/")
        if imp.source.starts_with("std/") {
            return self.collect_stdlib_import(imp, span);
        }

        // Otherwise, use opaque import (current behavior)
        self.collect_opaque_import(imp, span)
    }

    /// Collect a stdlib import by loading the .axle file and extracting real declarations.
    fn collect_stdlib_import(
        &mut self,
        imp: &axle_ast::ImportDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        // Load stdlib declarations (cached after first access)
        let decls = match get_stdlib_declarations(&imp.source) {
            Some(d) => d,
            None => {
                // Module not found; fall back to opaque import
                return self.collect_opaque_import(imp, span);
            }
        };

        for item in &imp.items {
            let resolved_name = item
                .alias
                .as_deref()
                .unwrap_or(item.name.as_str())
                .to_string();

            // Check if symbol already exists
            if let Some(existing) = self.symbol_table.lookup_in_current_scope(&resolved_name) {
                if matches!(existing.kind, SymbolKind::Function { .. }) {
                    // Skip builtins
                    continue;
                }
            }

            // Find the declaration in the loaded module
            if let Some(decl) = decls.iter().find(|d| d.name == item.name) {
                // Create a real symbol based on the declaration kind
                let kind = self.decl_to_symbol_kind(decl);
                let symbol = Symbol {
                    name: resolved_name,
                    kind,
                    symbol_type: AxleType::Named {
                        name: item.name.clone(),
                        generic_args: vec![],
                    },
                    span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            } else {
                // Item not found in stdlib module; define as opaque import
                let symbol = Symbol {
                    name: resolved_name,
                    kind: SymbolKind::Import {
                        source: imp.source.clone(),
                    },
                    symbol_type: AxleType::Inferred,
                    span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            }
        }
        Ok(())
    }

    /// Collect an opaque import (current behavior for non-stdlib imports).
    fn collect_opaque_import(
        &mut self,
        imp: &axle_ast::ImportDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        for item in &imp.items {
            let name = item
                .alias
                .as_deref()
                .unwrap_or(item.name.as_str())
                .to_string();

            // Check if symbol already exists - if it's a builtin function, allow re-import silently
            if let Some(existing) = self.symbol_table.lookup_in_current_scope(&name) {
                if matches!(existing.kind, SymbolKind::Function { .. }) {
                    // Skip only if it's a builtin (print, etc) that matches what we're importing
                    continue;
                }
                // Otherwise (e.g., duplicate import), define will fail appropriately
            }

            // Create Import symbol for all imports (builtin and stdlib)
            // These are resolved at link time
            let symbol = Symbol {
                name,
                kind: SymbolKind::Import {
                    source: imp.source.clone(),
                },
                symbol_type: AxleType::Inferred,
                span,
                mutability: Mutability::Const,
                is_shared: false,
                is_initialized: true,
            };
            self.symbol_table.define(symbol)?;
        }
        Ok(())
    }

    /// Convert a StdlibDecl to a SymbolKind for injection into the symbol table.
    fn decl_to_symbol_kind(&self, decl: &StdlibDecl) -> SymbolKind {
        match &decl.kind {
            StdlibDeclKind::Class { method_names } => SymbolKind::Class {
                fields: vec![], // Fields will be resolved later if needed
                methods: method_names.clone(),
                base: None,
            },
            StdlibDeclKind::Interface { method_names } => SymbolKind::Interface {
                methods: method_names
                    .iter()
                    .map(|name| {
                        (
                            name.clone(),
                            vec![],             // param types unknown
                            AxleType::Inferred, // return type unknown
                        )
                    })
                    .collect(),
            },
            StdlibDeclKind::Struct => SymbolKind::Struct {
                fields: vec![], // Fields will be resolved later if needed
            },
            StdlibDeclKind::Function => SymbolKind::Function {
                params: vec![],
                return_type: Box::new(AxleType::Inferred),
                throws: vec![],
            },
        }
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

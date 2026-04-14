//! Import resolution and collection.
//!
//! Handles all aspects of import processing:
//! - Classifying import sources (stdlib, local, external)
//! - Loading and caching stdlib declarations
//! - Collecting imports into the symbol table (stdlib, local, external)

use crate::stdlib_loader::StdlibLoader;
use crate::{
    stdlib_loader::StdlibDecl,
    SemanticResult, Symbol, SymbolKind,
};
use axle_ast::AxleType;
use axle_common::{STDLIB_MODULES, abi::fn_name};
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::path::PathBuf;

/// Classifies the source of an import statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportSource {
    /// Stdlib import: `"std/io"`, `"std/collections"`, etc.
    /// The string contains the full source path.
    Stdlib(String),
    /// Local import: `"./lib"` or `"../utils"`
    /// The PathBuf is normalized with .axle extension added if needed.
    Local(PathBuf),
    /// External package: `"axle-json"` or `"package-name"`
    /// TODO: Implement package resolution (requires package manager integration)
    External(String),
}

/// Parse an import source string into its classification.
///
/// Examples:
/// - `"std/io"` → `ImportSource::Stdlib("std/io")`
/// - `"./lib"` → `ImportSource::Local(PathBuf::from("./lib.axle"))`
/// - `"../utils/helpers"` → `ImportSource::Local(PathBuf::from("../utils/helpers.axle"))`
/// - `"axle-json"` → `ImportSource::External("axle-json")`
pub fn parse_import_source(source: &str) -> ImportSource {
    if source.starts_with("std/") {
        // Stdlib import: keep full source string for cache lookup
        ImportSource::Stdlib(source.to_string())
    } else if source.starts_with("./") || source.starts_with("../") {
        // Local import: convert to path with .axle extension if needed
        let path = PathBuf::from(if source.ends_with(".axle") {
            source.to_string()
        } else {
            format!("{}.axle", source)
        });
        ImportSource::Local(path)
    } else {
        // External package import
        ImportSource::External(source.to_string())
    }
}

/// Lazy-loaded stdlib declarations (cached after first load).
pub(crate) static STDLIB_CACHE: Lazy<HashMap<String, Vec<StdlibDecl>>> = Lazy::new(|| {
    let mut cache = HashMap::new();
    let mut loader = StdlibLoader::new();

    // Load all known stdlib modules once at first access
    for module in STDLIB_MODULES {
        match loader.load_module(module) {
            Ok(program) => {
                let decls = StdlibLoader::extract_declarations(program);
                cache.insert(module.to_string(), decls);
            }
            Err(e) => {
                eprintln!("Warning: Failed to load stdlib module '{}': {:?}", module, e);
            }
        }
    }
    cache
});

/// Get stdlib declarations for a module (cached).
pub(crate) fn get_stdlib_declarations(module: &str) -> Option<Vec<StdlibDecl>> {
    STDLIB_CACHE.get(module).cloned()
}

/// Check if a name is a known builtin function (pre-registered in global scope).
fn is_known_builtin(name: &str) -> bool {
    matches!(
        name,
        fn_name::PRINT
            | fn_name::PRINTLN
            | fn_name::EXIT
            | fn_name::SLEEP
            | fn_name::NOW
    )
}

/// Import collection methods for the Analyzer.
impl crate::Analyzer {
    /// Collect an import declaration into the symbol table.
    ///
    /// Dispatches to the appropriate handler based on import source:
    /// - Stdlib: loads real declarations from cached stdlib modules
    /// - Local: placeholder (TODO: implement file loading)
    /// - External: placeholder (TODO: implement package resolution)
    pub(crate) fn collect_import(
        &mut self,
        imp: &axle_ast::ImportDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        match parse_import_source(&imp.source) {
            ImportSource::Stdlib(source) => {
                // Load and register actual stdlib declarations
                self.collect_stdlib_import(imp, &source, span)
            }
            ImportSource::Local(_path) => {
                // TODO: Phase 10 (CLI-BUILD) —Implement local file loading
                // Need to: load .axle file from path relative to current source,
                // parse it, and register its declarations in symbol table
                self.collect_opaque_import(imp, span)
            }
            ImportSource::External(_package) => {
                // TODO: Phase 10 (CLI-BUILD) —Implement package manager resolution
                // Need to: integrate with package registry to locate and load packages
                // For now: treat as opaque import that will be resolved at link time
                self.collect_opaque_import(imp, span)
            }
        }
    }

    /// Collect a stdlib import by loading the .axle file and extracting real declarations.
    fn collect_stdlib_import(
        &mut self,
        imp: &axle_ast::ImportDecl,
        source: &str,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        // Load stdlib declarations (cached after first access)
        let decls = match get_stdlib_declarations(source) {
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

            // Skip known builtins (they're pre-registered in global scope)
            if is_known_builtin(&resolved_name) {
                continue;
            }

            // Find the declaration in the loaded module
            if let Some(decl) = decls.iter().find(|d| d.name == item.name) {
                // Create a real symbol based on the declaration kind
                let kind = crate::stdlib_loader::decl_to_symbol_kind(decl);
                let symbol = Symbol::new_declaration(
                    resolved_name,
                    kind,
                    AxleType::Named {
                        name: item.name.clone(),
                        generic_args: vec![],
                    },
                    span,
                );
                self.symbol_table.define(symbol)?;
            } else {
                // Item not found in stdlib module; define as opaque import
                let symbol = Symbol::new_declaration(
                    resolved_name,
                    SymbolKind::Import {
                        source: imp.source.clone(),
                    },
                    AxleType::Inferred,
                    span,
                );
                self.symbol_table.define(symbol)?;
            }
        }
        Ok(())
    }

    /// Collect an opaque import (current behavior for non-stdlib imports).
    ///
    /// Used for local and external imports that cannot be resolved at compile time.
    /// Creates placeholder Import symbols that will be resolved at link time.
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

            // Skip known builtins (they're pre-registered in global scope)
            if is_known_builtin(&name) {
                continue;
            }

            // Create Import symbol for all imports
            // These are resolved at link time
            let symbol = Symbol::new_declaration(
                name,
                SymbolKind::Import {
                    source: imp.source.clone(),
                },
                AxleType::Inferred,
                span,
            );
            self.symbol_table.define(symbol)?;
        }
        Ok(())
    }
}

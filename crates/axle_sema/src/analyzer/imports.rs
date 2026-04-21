//! Import resolution and collection.
//!
//! Handles all aspects of import processing:
//! - Classifying import sources (stdlib, local, external)
//! - Loading and caching stdlib declarations
//! - Collecting imports into the symbol table (stdlib, local, external)

use crate::{SemanticResult, Symbol, SymbolKind};
use axle_ast::AxleType;
use axle_common::abi::fn_name;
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
    /// - Local: validates file exists (full loading: Phase 10)
    /// - External: validates package exists (requires package manager: Phase 10)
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
                // Phase 10 (CLI-BUILD): full local module loading with file-relative path resolution.
                // For now: register all local imports as opaque (link-time / multi-file compilation).
                // Checking file existence here is incorrect because the path is relative to the
                // *source file* being analyzed, but the analyzer has no current-file context.
                self.collect_opaque_import(imp, span)
            }
            ImportSource::External(_package) => {
                // TODO: Phase 10 (CLI-BUILD) —Implement package manager resolution
                // For now: treat as opaque import that will be resolved at link time
                self.collect_opaque_import(imp, span)
            }
        }
    }

    /// Collect a stdlib import.
    ///
    /// Audit §10 + §6.4 — stdlib imports no longer re-parse `.axle`
    /// files on every user compilation (diagnostic F5). Each
    /// imported name is registered as an opaque link-time symbol
    /// and will resolve against the embedded `stdlib.bc` produced
    /// by `axle_stdlib/build.rs`. The `StdlibMetadata` (also
    /// embedded, see `axle_stdlib::STDLIB_METADATA`) carries the
    /// real signature when sema needs it; a follow-up pass will
    /// consult it to type-check precise uses of `File` / `Socket`
    /// / etc. Until then opaque resolution matches the pre-refonte
    /// behaviour for every stdlib name that isn't a prelude
    /// builtin.
    fn collect_stdlib_import(
        &mut self,
        imp: &axle_ast::ImportDecl,
        source: &str,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        // Validate against the injected `StdlibMetadata.modules`
        // list when available — that's the authoritative inventory,
        // emitted from `axle_stdlib/axle/prelude.toml` +
        // `axle/*.axle` at stdlib-build time. No metadata ⇒ no
        // validation (avoid false negatives in unit tests).
        if let Some(meta) = &self.stdlib_meta {
            let known = meta.modules.iter().any(|m| m.path == source);
            if !known {
                eprintln!(
                    "warning: stdlib module '{}' is not in the embedded catalog (treating as opaque)",
                    source
                );
            }
        }
        self.collect_opaque_import(imp, span)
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

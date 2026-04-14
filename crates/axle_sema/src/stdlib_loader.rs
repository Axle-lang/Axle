//! Stdlib module loader - loads and caches .axle files from the stdlib directory

use axle_ast::{AxleType, DeclarationKind, Program};
use crate::SymbolKind;
use std::collections::HashMap;
use std::path::PathBuf;

/// Loads and caches stdlib modules (.axle files)
pub struct StdlibLoader {
    cache: HashMap<String, Program>,
    stdlib_dir: PathBuf,
}

impl StdlibLoader {
    /// Create a new loader with default stdlib directory
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
            stdlib_dir: Self::resolve_stdlib_dir(),
        }
    }

    /// Create a loader with explicit stdlib directory (for testing)
    pub fn with_dir(dir: PathBuf) -> Self {
        Self {
            cache: HashMap::new(),
            stdlib_dir: dir,
        }
    }

    /// Resolve stdlib directory: AXLE_STDLIB_DIR env var → fallback to crates/axle_stdlib/src
    fn resolve_stdlib_dir() -> PathBuf {
        if let Ok(dir) = std::env::var("AXLE_STDLIB_DIR") {
            return PathBuf::from(dir);
        }
        PathBuf::from("crates/axle_stdlib/src")
    }

    /// Resolve "std/io" → PathBuf to io.axle file
    fn resolve_path(&self, source: &str) -> PathBuf {
        let filename = source.trim_start_matches("std/").replace('/', "_");
        self.stdlib_dir.join(format!("{}.axle", filename))
    }

    /// Load, tokenize, parse and cache a stdlib module
    pub fn load_module(&mut self, source: &str) -> Result<&Program, StdlibLoadError> {
        // Use entry() for efficient lookup + insert
        if self.cache.contains_key(source) {
            return Ok(&self.cache[source]);
        }

        // Resolve file path
        let path = self.resolve_path(source);

        // Read file
        let source_code = std::fs::read_to_string(&path)
            .map_err(|_| StdlibLoadError::FileNotFound(path.clone()))?;

        // Tokenize
        let tokens = axle_lexer::tokenize(&source_code).map_err(StdlibLoadError::LexError)?;

        // Parse
        let program = axle_parser::parse(tokens).map_err(StdlibLoadError::ParseError)?;

        // Cache and return
        self.cache.insert(source.to_string(), program);
        Ok(&self.cache[source])
    }

    /// Extract exportable declarations from a stdlib module
    pub fn extract_declarations(program: &Program) -> Vec<StdlibDecl> {
        let mut decls = Vec::new();

        for decl in &program.declarations {
            match &decl.kind {
                DeclarationKind::Class(c) => {
                    let method_names: Vec<String> = c
                        .members
                        .iter()
                        .filter_map(|m| {
                            if let axle_ast::ClassMember::Method(method) = m {
                                Some(method.name.clone())
                            } else {
                                None
                            }
                        })
                        .collect();
                    decls.push(StdlibDecl {
                        name: c.name.clone(),
                        kind: StdlibDeclKind::Class { method_names },
                    });
                }
                DeclarationKind::Function(f) => {
                    decls.push(StdlibDecl {
                        name: f.name.clone(),
                        kind: StdlibDeclKind::Function,
                    });
                }
                DeclarationKind::Interface(iface) => {
                    let method_names: Vec<String> =
                        iface.methods.iter().map(|m| m.name.clone()).collect();
                    decls.push(StdlibDecl {
                        name: iface.name.clone(),
                        kind: StdlibDeclKind::Interface { method_names },
                    });
                }
                DeclarationKind::Struct(s) => {
                    decls.push(StdlibDecl {
                        name: s.name.clone(),
                        kind: StdlibDeclKind::Struct,
                    });
                }
                _ => {} // Ignore imports, variables, etc.
            }
        }

        decls
    }
}

/// Convert a StdlibDecl to a SymbolKind for injection into the symbol table.
pub fn decl_to_symbol_kind(decl: &StdlibDecl) -> SymbolKind {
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
            is_variadic: false,
        },
    }
}

impl Default for StdlibLoader {
    fn default() -> Self {
        Self::new()
    }
}

/// A declaration exported from a stdlib module
#[derive(Debug, Clone)]
pub struct StdlibDecl {
    pub name: String,
    pub kind: StdlibDeclKind,
}

/// Kind of declaration in stdlib module
#[derive(Debug, Clone)]
pub enum StdlibDeclKind {
    Class { method_names: Vec<String> },
    Interface { method_names: Vec<String> },
    Struct,
    Function,
}

/// Errors when loading a stdlib module
#[derive(Debug)]
pub enum StdlibLoadError {
    FileNotFound(PathBuf),
    ParseError(Vec<axle_parser::ParseError>),
    LexError(Vec<axle_lexer::LexError>),
}

impl std::fmt::Display for StdlibLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FileNotFound(path) => write!(f, "Stdlib module not found: {}", path.display()),
            Self::ParseError(errors) => {
                write!(f, "Failed to parse stdlib module: {} errors", errors.len())
            }
            Self::LexError(errors) => {
                write!(f, "Failed to lex stdlib module: {} errors", errors.len())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stdlib_loader_new() {
        let loader = StdlibLoader::new();
        assert_eq!(loader.cache.len(), 0);
    }

    #[test]
    fn test_resolve_path() {
        let loader = StdlibLoader::with_dir(PathBuf::from("/tmp"));
        let path = loader.resolve_path("std/io");
        assert_eq!(path, PathBuf::from("/tmp/io.axle"));
    }

    #[test]
    fn test_resolve_path_nested() {
        let loader = StdlibLoader::with_dir(PathBuf::from("/tmp"));
        let path = loader.resolve_path("std/collections");
        assert_eq!(path, PathBuf::from("/tmp/collections.axle"));
    }
}

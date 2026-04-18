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

    /// Resolve stdlib directory: AXLE_STDLIB_DIR env var → fallback
    /// to `crates/axle_stdlib/axle`.
    ///
    /// Layout reflects audit `AXLE_STDLIB_REFONTE.md` §4.2: the
    /// `.axle` sources live under `crates/axle_stdlib/axle/`,
    /// separated from the Rust impls under `crates/axle_stdlib/native/`.
    fn resolve_stdlib_dir() -> PathBuf {
        if let Ok(dir) = std::env::var("AXLE_STDLIB_DIR") {
            return PathBuf::from(dir);
        }
        PathBuf::from("crates/axle_stdlib/axle")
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
                    let fields: Vec<(String, AxleType)> = c
                        .members
                        .iter()
                        .filter_map(|m| {
                            if let axle_ast::ClassMember::Field(f) = m {
                                Some((f.name.clone(), f.field_type.clone()))
                            } else {
                                None
                            }
                        })
                        .collect();
                    let methods: Vec<(String, Vec<AxleType>, AxleType)> = c
                        .members
                        .iter()
                        .filter_map(|m| {
                            if let axle_ast::ClassMember::Method(method) = m {
                                let param_types = method
                                    .params
                                    .iter()
                                    .map(|p| p.param_type.clone())
                                    .collect();
                                Some((
                                    method.name.clone(),
                                    param_types,
                                    method.return_type.clone(),
                                ))
                            } else {
                                None
                            }
                        })
                        .collect();
                    decls.push(StdlibDecl {
                        name: c.name.clone(),
                        kind: StdlibDeclKind::Class { fields, methods },
                    });
                }
                DeclarationKind::Function(f) => {
                    let param_types = f.params.iter().map(|p| p.param_type.clone()).collect();
                    let throws: Vec<String> = f
                        .throws
                        .iter()
                        .map(|t| format!("{}", t))
                        .collect();
                    decls.push(StdlibDecl {
                        name: f.name.clone(),
                        kind: StdlibDeclKind::Function {
                            params: param_types,
                            return_type: f.return_type.clone(),
                            throws,
                        },
                    });
                }
                DeclarationKind::Interface(iface) => {
                    let methods: Vec<(String, Vec<AxleType>, AxleType)> = iface
                        .methods
                        .iter()
                        .map(|m| {
                            let param_types =
                                m.params.iter().map(|p| p.param_type.clone()).collect();
                            (m.name.clone(), param_types, m.return_type.clone())
                        })
                        .collect();
                    decls.push(StdlibDecl {
                        name: iface.name.clone(),
                        kind: StdlibDeclKind::Interface { methods },
                    });
                }
                DeclarationKind::Struct(s) => {
                    let fields: Vec<(String, AxleType)> = s
                        .fields
                        .iter()
                        .map(|f| (f.name.clone(), f.field_type.clone()))
                        .collect();
                    let methods: Vec<(String, Vec<AxleType>, AxleType)> = s
                        .methods
                        .iter()
                        .map(|m| {
                            let param_types =
                                m.params.iter().map(|p| p.param_type.clone()).collect();
                            (m.name.clone(), param_types, m.return_type.clone())
                        })
                        .collect();
                    decls.push(StdlibDecl {
                        name: s.name.clone(),
                        kind: StdlibDeclKind::Struct { fields, methods },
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
        StdlibDeclKind::Class { fields, methods } => SymbolKind::Class {
            fields: fields.iter().map(|(name, ty)| (name.clone(), ty.clone())).collect(),
            methods: methods.iter().map(|(name, _, _)| name.clone()).collect(),
            base: None,
            interfaces: vec![],
        },
        StdlibDeclKind::Interface { methods } => SymbolKind::Interface {
            methods: methods
                .iter()
                .map(|(name, params, ret)| (name.clone(), params.clone(), ret.clone()))
                .collect(),
        },
        StdlibDeclKind::Struct { fields, methods: _ } => SymbolKind::Struct {
            fields: fields.iter().map(|(name, ty)| (name.clone(), ty.clone())).collect(),
            implements: vec![],
        },
        StdlibDeclKind::Function { params, return_type, throws } => SymbolKind::Function {
            params: params.clone(),
            return_type: Box::new(return_type.clone()),
            throws: throws.clone(),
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
    /// Class with (field_name, field_type) pairs and (method_name, param_types, return_type) triples.
    Class {
        fields: Vec<(String, AxleType)>,
        methods: Vec<(String, Vec<AxleType>, AxleType)>,
    },
    /// Interface with (method_name, param_types, return_type) triples.
    Interface {
        methods: Vec<(String, Vec<AxleType>, AxleType)>,
    },
    /// Struct with (field_name, field_type) pairs and method signatures.
    Struct {
        fields: Vec<(String, AxleType)>,
        methods: Vec<(String, Vec<AxleType>, AxleType)>,
    },
    /// Top-level function with full signature.
    Function {
        params: Vec<AxleType>,
        return_type: AxleType,
        throws: Vec<String>,
    },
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

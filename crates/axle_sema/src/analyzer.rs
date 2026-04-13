//! Semantic analyzer module dispatcher.
//!
//! Coordinator that runs four passes of semantic analysis:
//! - Pass 1: Declaration collection (declarations module)
//! - Pass 2: Type checking (type_check module)
//! - Pass 3: Type inference (type_infer module)
//! - Pass 4: Exception checking (type_infer module)

#[path = "analyzer/declarations.rs"]
pub mod declarations;
#[path = "analyzer/messages.rs"]
pub mod messages;
#[path = "analyzer/type_check.rs"]
pub mod type_check;
#[path = "analyzer/type_infer.rs"]
pub mod type_infer;

use crate::{
    NodeKey, NodeRegistry, SemanticError, SemanticResult, Symbol, SymbolKind, SymbolTable,
    TypedProgram,
};
use axle_ast::{AxleType, Mutability, Program};
use axle_common::abi::fn_name;
use std::collections::HashMap;

/// Semantic analyzer for the Axle compiler.
///
/// Performs four passes of semantic analysis:
/// 1. Declaration collection: gather all top-level declarations
/// 2. Type checking: verify type consistency
/// 3. Type inference: infer types for untyped declarations (`auto x = expr`)
/// 4. Exception checking: validate exception handling (currently a no-op stub)
///
/// Errors are accumulated across passes so multiple diagnostics can be
/// reported in a single compilation attempt. Call [`Analyzer::analyze`] to
/// run all passes and obtain a [`TypedProgram`] or the accumulated errors.
pub struct Analyzer {
    pub(crate) symbol_table: SymbolTable,
    /// Maps each visited expression node (by span start offset) to its inferred type.
    pub(crate) type_map: HashMap<NodeKey, AxleType>,
    pub(crate) errors: Vec<SemanticError>,
    /// Return type of the function currently being type-checked, or `None` at
    /// global scope.
    pub(crate) current_function_return_type: Option<AxleType>,
    /// Registry of all analyzed nodes with their resolved types (stable ID-based tracking).
    pub(crate) node_registry: NodeRegistry,
}

impl Analyzer {
    /// Create a new analyzer with built-in functions pre-registered.
    ///
    /// Registers the `print` built-in into the global scope. This is the only
    /// place where a define error would be catastrophic and impossible to handle
    /// gracefully — the global scope is always empty at construction, so a
    /// duplicate cannot occur. Any failure here is a programming error, not a
    /// user error.
    pub fn new() -> Self {
        let mut symbol_table = SymbolTable::new();
        Self::register_builtins(&mut symbol_table);
        Self {
            symbol_table,
            type_map: HashMap::new(),
            errors: Vec::new(),
            current_function_return_type: None,
            node_registry: NodeRegistry::new(),
        }
    }

    /// Register built-in functions into a freshly created global scope.
    ///
    /// # Panics
    /// Panics only if two built-ins share the same name, which is a
    /// compile-time programming error in this module, not a user error.
    fn register_builtins(symbol_table: &mut SymbolTable) {
        let builtins: &[(&str, Vec<AxleType>, AxleType)] = &[
            // I/O
            (fn_name::PRINT, vec![AxleType::Inferred], AxleType::Void),
            (fn_name::PRINTLN, vec![AxleType::Inferred], AxleType::Void),
            // System
            (fn_name::EXIT, vec![AxleType::I32], AxleType::Void),
            (fn_name::SLEEP, vec![AxleType::I64], AxleType::Void),
            (fn_name::NOW, vec![], AxleType::I64),
        ];

        for (name, params, return_type) in builtins {
            let symbol = Symbol {
                name: (*name).to_string(),
                kind: SymbolKind::Function {
                    params: params.clone(),
                    return_type: Box::new(return_type.clone()),
                    throws: vec![],
                },
                symbol_type: AxleType::Void,
                span: axle_ast::Span::new(0, 0),
                mutability: Mutability::Const,
                is_shared: false,
                is_initialized: true,
            };
            // Panic is acceptable here: duplicate built-in names are a
            // programming error in this file, caught immediately in tests.
            symbol_table.define(symbol).unwrap_or_else(|_| {
                panic!(
                    "Built-in '{}' registered twice — fix register_builtins()",
                    name
                )
            });
        }
    }

    /// Register function parameters in the current scope.
    ///
    /// # Arguments
    /// * `func` - Function declaration with parameters to register
    /// * `strict` - If true, fails on duplicates (Pass 2). If false, skips silently (Pass 3).
    fn register_function_params(&mut self, func: &axle_ast::FunctionDecl, strict: bool) -> SemanticResult<()> {
        for param in &func.params {
            let param_symbol = Symbol {
                name: param.name.clone(),
                kind: SymbolKind::Parameter,
                symbol_type: param.param_type.clone(),
                span: param.span,
                mutability: Mutability::Const,
                is_shared: false,
                is_initialized: true,
            };
            if strict {
                self.symbol_table.define(param_symbol)?;
            } else {
                self.symbol_table.define_if_absent(param_symbol);
            }
        }
        Ok(())
    }

    pub(crate) fn register_function_params_strict(
        &mut self,
        func: &axle_ast::FunctionDecl,
    ) -> SemanticResult<()> {
        self.register_function_params(func, true)
    }

    pub(crate) fn register_function_params_lenient(&mut self, func: &axle_ast::FunctionDecl) -> SemanticResult<()> {
        self.register_function_params(func, false)
    }

    /// Extract inner type from Pointer/Nullable/Future/AsyncFuture.
    fn extract_inner(ty: &AxleType) -> Option<&AxleType> {
        match ty {
            AxleType::Pointer(i) | AxleType::Nullable(i)
            | AxleType::Future(i) | AxleType::AsyncFuture(i) => Some(i),
            _ => None,
        }
    }

    /// Check if a type exists: built-in types valid, Named types validated against symbol table.
    fn type_exists(&self, ty: &AxleType, span: axle_ast::Span) -> Result<(), SemanticError> {
        if ty.is_builtin() {
            return Ok(());
        }

        match ty {
            AxleType::Named { name, .. } => {
                self.symbol_table.lookup(name).map(|_| ())
                    .ok_or_else(|| SemanticError::undefined_type(name, span))
            }
            AxleType::Array { element_type, .. } => {
                self.type_exists(element_type, span)
            }
            AxleType::Tuple(types) => {
                types.iter().try_for_each(|t| self.type_exists(t, span))
            }
            AxleType::Function { params, return_type, .. } => {
                params.iter().try_for_each(|p| self.type_exists(p, span))?;
                self.type_exists(return_type, span)
            }
            AxleType::Pointer(inner) | AxleType::Nullable(inner)
            | AxleType::Future(inner) | AxleType::AsyncFuture(inner) => {
                self.type_exists(inner, span)
            }
            _ => Err(SemanticError::new(
                crate::error::ErrorCode::E0014,
                format!("Unknown type: {:?}", ty),
                span,
            )),
        }
    }

    /// Infer the element type of an iterable for loop iteration.
    ///
    /// Extracts the element type from:
    /// - Range expressions: the type of the left operand (e.g., `0..10` → i32)
    /// - Named types with generic args: the first type argument (e.g., `ArrayList<String>` → String)
    /// - Other types: the iterable type itself
    pub(crate) fn infer_iter_element_type(
        &mut self,
        iterable: &axle_ast::Expression,
        iterable_type: AxleType,
    ) -> SemanticResult<AxleType> {
        let element_type = match &iterable.kind {
            // For range expressions (e.g., 0..10), infer from the left operand
            axle_ast::ExpressionKind::Binary {
                left,
                op: axle_ast::BinaryOp::Range,
                ..
            } => self.infer_expr_type(left)?,
            // For arrays/collections, try to extract the element type
            _ => {
                // If the iterable type is a generic type like ArrayList<T> or similar,
                // try to extract the generic parameter
                match &iterable_type {
                    AxleType::Named { generic_args, .. } if !generic_args.is_empty() => {
                        // By convention, first generic arg is the element type (e.g., ArrayList<T> → T)
                        generic_args[0].clone()
                    }
                    _ => iterable_type,
                }
            }
        };
        Ok(element_type)
    }

    /// Perform complete semantic analysis on a program.
    ///
    /// Runs four passes in order:
    /// 1. Declaration collection — all top-level symbols registered
    /// 2. Type checking — statement and expression types verified
    /// 3. Type inference — `auto` variable types resolved (stub, phase 05)
    /// 4. Exception checking — throw/catch consistency (stub, phase 05)
    ///
    /// # Errors
    /// Returns all accumulated [`SemanticError`]s if any pass produced errors.
    /// Errors from different passes can be returned together.
    pub fn analyze(&mut self, program: &Program) -> SemanticResult<TypedProgram> {
        self.collect_declarations(program)?;
        self.check_types(program)?;
        self.infer_types(program)?;
        self.check_exceptions(program)?;

        if self.errors.is_empty() {
            // Clone is required: program is borrowed from the caller and must
            // remain valid independently; type_map and node_registry are moved
            // out to avoid a second allocation.
            Ok(TypedProgram {
                program: program.clone(),
                node_registry: std::mem::take(&mut self.node_registry),
                type_map: std::mem::take(&mut self.type_map),
            })
        } else {
            Err(std::mem::take(&mut self.errors))
        }
    }
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_analyzer_creation() {
        let _analyzer = Analyzer::new();
    }
}

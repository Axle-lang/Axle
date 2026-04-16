//! Identifier and `this` expression type resolution.
//!
//! Looks the name up in the symbol table and returns its type.
//! If the name is unbound, returns `SemanticError::undefined_variable`.

use crate::{SemanticError, SemanticResult};
use axle_ast::{AxleType, Span};

impl crate::Analyzer {
    /// Resolve the type of an `Identifier(name)` expression.
    ///
    /// # Errors
    /// Returns [`SemanticError::undefined_variable`] if `name` is not bound
    /// in any enclosing scope.
    pub(crate) fn infer_identifier_type(
        &mut self,
        name: &str,
        span: Span,
    ) -> SemanticResult<AxleType> {
        self.symbol_table
            .lookup(name)
            .map(|s| s.symbol_type)
            .ok_or_else(|| vec![SemanticError::undefined_variable(name, span)])
    }
}

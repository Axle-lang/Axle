//! Identifier and `this` expression type resolution.
//!
//! Identifier: looks the name up in the symbol table and returns its type.
//! Also writes the legacy span-keyed type_map (to be removed in Phase F).
//! If the name is unbound, returns `SemanticError::undefined_variable`.

use crate::{NodeKey, SemanticError, SemanticResult};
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
        let sym = self.symbol_table.lookup(name);
        let symbol_type = sym
            .map(|s| s.symbol_type)
            .ok_or_else(|| vec![SemanticError::undefined_variable(name, span)])?;

        // Keep the legacy span-keyed map fed for backwards compatibility;
        // will be removed in Phase F.
        self.type_map
            .insert(NodeKey::new(span.start), symbol_type.clone());

        Ok(symbol_type)
    }
}

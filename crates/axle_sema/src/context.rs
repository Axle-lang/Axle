/// Unified Semantic Analysis Context
///
/// Consolidates all mutable state required during semantic analysis passes
/// into a single struct, reducing fragmentation and improving locality.
///
/// This replaces the multi-field `Analyzer` struct as the primary context carrier.

use crate::{NodeRegistry, SemanticError, SymbolTable};

/// The complete context for semantic analysis.
///
/// All passes (Pass 1–4) work through this context, which maintains:
/// - Symbol table for name resolution
/// - Node registry for type tracking
/// - Accumulated errors
pub struct SemanticContext {
    /// The symbol table built during Pass 1 and queried in Pass 2–3.
    pub symbol_table: SymbolTable,

    /// The node registry populated during Pass 2–3.
    pub node_registry: NodeRegistry,

    /// Errors accumulated during analysis (collected, not returned immediately).
    pub errors: Vec<SemanticError>,
}

impl SemanticContext {
    /// Create a new, empty semantic context.
    pub fn new() -> Self {
        Self {
            symbol_table: SymbolTable::new(),
            node_registry: NodeRegistry::new(),
            errors: Vec::new(),
        }
    }

    /// Check if any errors have been accumulated.
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// Add an error to the accumulator.
    pub fn add_error(&mut self, error: SemanticError) {
        self.errors.push(error);
    }

    /// Add multiple errors at once.
    pub fn add_errors(&mut self, errors: Vec<SemanticError>) {
        self.errors.extend(errors);
    }

    /// Extract all accumulated errors (leaving the context with an empty error list).
    pub fn take_errors(&mut self) -> Vec<SemanticError> {
        std::mem::take(&mut self.errors)
    }

    /// Clear all accumulated errors.
    pub fn clear_errors(&mut self) {
        self.errors.clear();
    }

    /// Get the number of accumulated errors.
    pub fn error_count(&self) -> usize {
        self.errors.len()
    }
}

impl Default for SemanticContext {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_context_creation() {
        let ctx = SemanticContext::new();
        assert!(!ctx.has_errors());
        assert_eq!(ctx.error_count(), 0);
    }

    #[test]
    fn test_error_accumulation() {
        let mut ctx = SemanticContext::new();
        assert!(!ctx.has_errors());

        ctx.add_error(SemanticError::new(
            crate::error::ErrorCode::E0001,
            "Test error 1",
            axle_ast::Span::dummy(),
        ));
        assert!(ctx.has_errors());
        assert_eq!(ctx.error_count(), 1);

        ctx.add_error(SemanticError::new(
            crate::error::ErrorCode::E0002,
            "Test error 2",
            axle_ast::Span::dummy(),
        ));
        assert_eq!(ctx.error_count(), 2);
    }

    #[test]
    fn test_error_extraction() {
        let mut ctx = SemanticContext::new();
        ctx.add_error(SemanticError::new(
            crate::error::ErrorCode::E0001,
            "Error",
            axle_ast::Span::dummy(),
        ));

        let errors = ctx.take_errors();
        assert_eq!(errors.len(), 1);
        assert_eq!(ctx.error_count(), 0);
    }

    #[test]
    fn test_error_clearing() {
        let mut ctx = SemanticContext::new();
        ctx.add_error(SemanticError::new(
            crate::error::ErrorCode::E0001,
            "Error",
            axle_ast::Span::dummy(),
        ));

        ctx.clear_errors();
        assert_eq!(ctx.error_count(), 0);
    }
}

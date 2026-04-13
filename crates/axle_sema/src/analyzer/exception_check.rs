//! Pass 4: Exception flow analysis (checked exceptions).
//!
//! Validates that all calls to functions with `throws X` are either:
//! 1. Wrapped in a try-catch that catches X
//! 2. Inside a function that also declares `throws X` (propagation)
//!
//! Currently a stub for Phase 12.

use crate::SemanticResult;
use axle_ast::Program;

/// Pass 4 implementation: check exception flow.
impl crate::Analyzer {
    /// Pass 4: exception flow analysis (stub - Phase 12).
    pub(crate) fn check_exceptions(&mut self, _program: &Program) -> SemanticResult<()> {
        // TODO(Phase 12): Implement checked exception analysis
        Ok(())
    }
}

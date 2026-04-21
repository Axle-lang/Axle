//! Pass 5 entry point — ownership checks (move + borrow).
//!
//! Historically also populated an `OwnershipMap` mirror of parameter
//! kinds, but no downstream pass ever read it. That map was retired
//! alongside `storage_strategy` in audit V4 §18 Phase G.2; what's
//! left is the pair of diagnostics passes (E0280 for own<>, E0281
//! for mut<>).

use crate::SemanticResult;
use axle_ast::Program;

impl crate::Analyzer {
    pub(crate) fn run_ownership_pass(&mut self, program: &Program) -> SemanticResult<()> {
        self.check_owned_params(program)?;
        self.check_mut_params(program)?;
        Ok(())
    }
}

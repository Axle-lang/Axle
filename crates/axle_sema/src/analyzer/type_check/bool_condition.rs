//! Boolean-condition checks used by control-flow statements.
//!
//! Two variants exist:
//! - [`check_boolean_condition_strict`] — `if` and C-style `for`: the
//!   condition must be exactly `AxleType::Boolean`.
//! - [`check_loop_condition`] — `while` and `do-while`: accepts
//!   `Boolean` or `Inferred` (the latter resolves in Pass 3).

use crate::{SemanticError, SemanticResult};
use axle_ast::AxleType;

impl crate::Analyzer {
    pub(super) fn check_boolean_condition_strict(
        &mut self,
        condition: &mut axle_ast::Expression,
        context_label: &str,
    ) -> SemanticResult<()> {
        let cond_span = condition.span;
        let cond_type = self.infer_expr_type(condition)?;
        if cond_type != AxleType::Boolean {
            self.errors.push(SemanticError::new(
                crate::error::ErrorCode::E0001,
                &format!("{} condition must be bool", context_label),
                cond_span,
            ));
        }
        Ok(())
    }

    /// Helper: Validate that a loop condition is boolean — tolerant
    /// form.
    ///
    /// Used by `while` and `do-while`: accepts both `Boolean` and
    /// `Inferred` (the latter gets resolved by Pass 3). The tolerance
    /// matches the historical behaviour and shouldn't be widened
    /// without a deliberate decision.
    pub(super) fn check_loop_condition(
        &mut self,
        condition: &mut axle_ast::Expression,
        loop_kind: &str,
    ) -> SemanticResult<()> {
        let cond_span = condition.span;
        let cond_type = self.infer_expr_type(condition)?;

        if cond_type != AxleType::Boolean && cond_type != AxleType::Inferred {
            self.errors.push(SemanticError::type_mismatch(
                &format!("{} condition must be bool", loop_kind),
                cond_span,
            ));
        }
        Ok(())
    }
}

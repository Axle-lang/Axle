//! Ternary expression resolution: `cond ? then : else`.
//!
//! Requires the condition to be `Boolean` and both branches to be
//! type-compatible. Returns the `then` branch type (compatible with the
//! `else` type by [`TypeChecker::is_assignable`]).

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Expression};

impl crate::Analyzer {
    /// Resolve the result type of a ternary expression.
    pub(crate) fn infer_ternary_expr(
        &mut self,
        condition: &mut Expression,
        then_expr: &mut Expression,
        else_expr: &mut Expression,
    ) -> SemanticResult<AxleType> {
        let cond_span = condition.span;
        let cond_type = self.infer_expr_type(condition)?;
        if cond_type != AxleType::Boolean {
            return Err(vec![SemanticError::new(
                crate::error::ErrorCode::E0001,
                "Ternary condition must be bool",
                cond_span,
            )]);
        }
        let then_type = self.infer_expr_type(then_expr)?;
        let else_span = else_expr.span;
        let else_type = self.infer_expr_type(else_expr)?;

        if !TypeChecker::is_assignable(&then_type, &else_type) {
            return Err(vec![SemanticError::new(
                crate::error::ErrorCode::E0001,
                format!(
                    "Ternary branches have incompatible types: {} vs {}",
                    then_type, else_type
                ),
                else_span,
            )]);
        }
        Ok(then_type)
    }
}

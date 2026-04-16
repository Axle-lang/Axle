//! `match value { pat => body, ... }` expression resolution.
//!
//! The first arm's body type is the result type. Remaining arms must be
//! assignable to it; mismatches are accumulated (errors) rather than
//! aborting the whole pass.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Expression, MatchArm};

impl crate::Analyzer {
    /// Resolve the result type of a `match` expression from its value
    /// and arms. Walks the scrutinee so its `resolved_type` is set, then
    /// the body of every arm; the first arm drives the result type and
    /// every other arm must be assignable to it.
    pub(crate) fn infer_match_expr(
        &mut self,
        value: &mut Expression,
        arms: &mut [MatchArm],
    ) -> SemanticResult<AxleType> {
        // Walk the scrutinee — even when empty `arms` give us nothing
        // to drive the result type, the value must still carry a
        // resolved_type for Pass 6 (RESOLVED_TYPE_EVERYWHERE).
        let _ = self.infer_expr_type(value)?;

        if arms.is_empty() {
            return Ok(AxleType::Inferred);
        }
        let (first, rest) = arms.split_first_mut().expect("non-empty");
        let first_arm_type = self.infer_expr_type(&mut first.body)?;
        for arm in rest.iter_mut() {
            let arm_span = arm.span;
            let arm_type = self.infer_expr_type(&mut arm.body)?;
            if arm_type != first_arm_type
                && !TypeChecker::is_assignable(&first_arm_type, &arm_type)
            {
                self.errors.push(SemanticError::type_mismatch(
                    format!(
                        "Match arm type mismatch: expected {}, found {}",
                        first_arm_type, arm_type
                    ),
                    arm_span,
                ));
            }
        }
        Ok(first_arm_type)
    }
}

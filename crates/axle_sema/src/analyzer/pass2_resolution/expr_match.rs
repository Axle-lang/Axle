//! `match value { pat => body, ... }` expression resolution.
//!
//! The first arm's body type is the result type. Remaining arms must be
//! assignable to it; mismatches are accumulated (errors) rather than
//! aborting the whole pass.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, MatchArm};

impl crate::Analyzer {
    /// Resolve the result type of a `match` expression from its arms.
    pub(crate) fn infer_match_expr(
        &mut self,
        arms: &mut [MatchArm],
    ) -> SemanticResult<AxleType> {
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

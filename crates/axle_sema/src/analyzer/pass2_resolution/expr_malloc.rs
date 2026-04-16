//! `malloc<T>(n)` resolution.
//!
//! Validates that `n` is a numeric expression and returns `Pointer<T>`.

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Expression};

impl crate::Analyzer {
    /// Resolve the type of a `malloc<T>(count)` expression.
    pub(crate) fn infer_malloc_expr(
        &mut self,
        target_type: &AxleType,
        count: &mut Expression,
    ) -> SemanticResult<AxleType> {
        let count_span = count.span;
        let count_type = self.infer_expr_type(count)?;
        if !TypeChecker::is_numeric(&count_type) {
            return Err(vec![SemanticError::type_mismatch(
                "Malloc count must be numeric",
                count_span,
            )]);
        }
        Ok(AxleType::Pointer(Box::new(target_type.clone())))
    }
}

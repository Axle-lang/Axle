//! Array literal resolution: `[e0, e1, ...]`.
//!
//! Infers the element type from the first element, then validates that
//! every remaining element is assignable to it (accumulates mismatches
//! rather than short-circuiting).

use crate::{SemanticError, SemanticResult, TypeChecker};
use axle_ast::{AxleType, Expression, Span};

impl crate::Analyzer {
    /// Resolve the type of an `ArrayInit([e0, e1, ...])` expression.
    pub(crate) fn infer_array_init_expr(
        &mut self,
        elements: &mut [Expression],
        array_span: Span,
    ) -> SemanticResult<AxleType> {
        if elements.is_empty() {
            return Ok(AxleType::Array {
                element_type: Box::new(AxleType::Inferred),
                size: None,
            });
        }

        let (first, rest) = elements.split_first_mut().expect("non-empty");
        let elem_type = self.infer_expr_type(first)?;
        for elem in rest.iter_mut() {
            let elem_span = elem.span;
            let ty = self.infer_expr_type(elem)?;
            if !TypeChecker::is_assignable(&elem_type, &ty) {
                self.errors.push(SemanticError::type_mismatch(
                    format!(
                        "Array element type mismatch: expected {}, found {}",
                        elem_type, ty
                    ),
                    elem_span,
                ));
            }
        }

        let size_u64 = u64::try_from(elements.len()).map_err(|_| {
            vec![SemanticError::type_mismatch(
                "Array size exceeds u64 range",
                array_span,
            )]
        })?;

        Ok(AxleType::Array {
            element_type: Box::new(elem_type),
            size: Some(size_u64),
        })
    }
}

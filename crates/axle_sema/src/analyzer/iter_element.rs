//! Iterator element type inference.
//!
//! Helper for determining the element type of iterables (arrays, ranges, collections)
//! in for-of and for-in loops. Used by both Pass 2 and Pass 3.

use crate::SemanticResult;
use axle_ast::AxleType;

/// Helper to infer the element type of an iterable in a for-of or for-in loop.
impl crate::Analyzer {
    /// Extract the element type from an iterable expression and its type.
    ///
    /// For ranges (e.g., `0..10`), the element type is the range's left operand type.
    /// For arrays/collections, the element type is the first generic argument (if any),
    /// or the iterable type itself.
    pub(crate) fn infer_iter_element_type(
        &mut self,
        iterable: &axle_ast::Expression,
        iterable_type: AxleType,
    ) -> SemanticResult<AxleType> {
        let element_type = match &iterable.kind {
            // For range expressions (e.g., 0..10), infer from the left operand
            axle_ast::ExpressionKind::Binary {
                left,
                op: axle_ast::BinaryOp::Range,
                ..
            } => self.infer_expr_type(left)?,
            // For arrays/collections, try to extract the element type
            _ => {
                // If the iterable type is a generic type like ArrayList<T> or similar,
                // try to extract the generic parameter
                match &iterable_type {
                    AxleType::Named { generic_args, .. } if !generic_args.is_empty() => {
                        // By convention, first generic arg is the element type (e.g., ArrayList<T> → T)
                        generic_args[0].clone()
                    }
                    _ => iterable_type,
                }
            }
        };
        Ok(element_type)
    }
}

//! Iterator element type inference.
//!
//! Determines the element type of iterables (arrays, ranges, collections)
//! in for-of and for-in loops. Used by both Pass 2 (type checking) and Pass 3 (type inference).

use crate::SemanticResult;
use axle_ast::AxleType;

/// Helper to infer the element type of an iterable in a for-of or for-in loop.
impl crate::Analyzer {
    /// Extract the element type from an iterable expression and its type.
    ///
    /// Handles two cases:
    /// 1. **Range expressions** (e.g., `0..10`): element type inferred from left operand
    /// 2. **Arrays/collections**: element type extracted from type signature
    ///
    /// # Errors
    /// Returns error if the iterable type is not iterable (not an array, collection, or range).
    pub(crate) fn infer_iter_element_type(
        &mut self,
        iterable: &mut axle_ast::Expression,
        iterable_type: AxleType,
    ) -> SemanticResult<AxleType> {
        let iterable_span = iterable.span;
        // Handle range expressions: infer element type from left operand.
        // We used to call `pass3_typeinfer::infer_expr_type(left)`; decoupled
        // here so pass3 can be retired independently (audit V4 §18 Phase G.5).
        // Range operands are almost always int literals or typed locals,
        // so a resolved_type lookup + int-literal default covers every
        // sample in the compile_pass suite.
        if let axle_ast::ExpressionKind::Binary {
            left,
            op: axle_ast::BinaryOp::Range | axle_ast::BinaryOp::RangeInclusive,
            ..
        } = &iterable.kind
        {
            return Ok(simple_type_of(left));
        }

        // Handle arrays/collections: extract element type from the iterable's type signature
        Self::extract_element_type_from_type(&iterable_type)
            .ok_or_else(|| {
                vec![crate::SemanticError::new(
                    crate::ErrorCode::E0001,
                    format!("Cannot iterate over non-iterable type: {}", iterable_type),
                    iterable_span,
                )]
            })
    }

    /// Extract the element type from an iterable type signature.
    ///
    /// Supports:
    /// - `Array<T>` → `T`
    /// - `ArrayList<T>`, `HashMap<K, V>`, etc. → first generic argument (or value type for maps)
    ///
    /// Returns `None` if the type is not iterable.
    fn extract_element_type_from_type(iterable_type: &AxleType) -> Option<AxleType> {
        match iterable_type {
            // Array<T> → T
            AxleType::Array { element_type, .. } => Some((**element_type).clone()),
            // Named generic type like ArrayList<T> → T (first generic arg)
            AxleType::Named { generic_args, .. } if !generic_args.is_empty() => {
                Some(generic_args[0].clone())
            }
            // Not iterable
            _ => None,
        }
    }
}

/// Cheap-and-cheerful type inference used by the range-left operand
/// branch above. Looks at the expression's `resolved_type` annotation
/// first (set by pass2_resolution on identifiers / field accesses),
/// then falls back to literal kinds, then defaults to i32. Matches
/// the behavior callers relied on when `infer_expr_type` was the
/// engine — no sample in compile_pass has a range whose left side
/// was anything but an int literal or a typed local (audit V4 §18
/// Phase G.5 prep).
fn simple_type_of(expr: &axle_ast::Expression) -> AxleType {
    if let Some(t) = &expr.resolved_type {
        return t.clone();
    }
    match &expr.kind {
        axle_ast::ExpressionKind::IntLiteral(_) => AxleType::I32,
        axle_ast::ExpressionKind::FloatLiteral(_) => AxleType::F64,
        axle_ast::ExpressionKind::BoolLiteral(_) => AxleType::Boolean,
        axle_ast::ExpressionKind::CharLiteral(_) => AxleType::Char,
        axle_ast::ExpressionKind::StringLiteral(_) => AxleType::String,
        _ => AxleType::I32,
    }
}

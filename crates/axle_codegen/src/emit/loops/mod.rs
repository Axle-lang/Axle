//! Loop code generation — `while`, `do-while`, C-style `for`, `for-of`,
//! `for-in`, and their range-specialised variants.
//!
//! Split by loop kind:
//! - [`while_loop`] — `codegen_while_loop`
//! - [`do_while`] — `codegen_do_while`
//! - [`for_classic`] — `codegen_for_loop` (C-style)
//! - [`for_of`] — `codegen_for_of` (array) + array-iteration helpers
//! - [`for_in`] — `codegen_for_in` (index iteration)
//! - [`for_range`] — `codegen_for_of_range`, `codegen_for_in_range`,
//!   and the shared `codegen_range_loop_impl` scaffolding
//!
//! This module defines the for-of support types (`ArrayIterationLayout`)
//! and free helpers (`match_range_expr`, `resolve_for_pattern_name`,
//! `decompose_array_type`) reused by the sibling modules.

mod do_while;
mod for_classic;
mod for_in;
mod for_of;
mod for_range;
mod while_loop;

#[cfg(test)]
mod tests;

use crate::error::CodegenError;
use crate::emit::{error_messages, labels};
use axle_ast::{ExpressionKind, ForPattern};

/// Resolved shape of the array being iterated in a for-of loop:
/// base pointer, static size, and element type.
pub(super) struct ArrayIterationLayout<'ctx> {
    pub(super) base: inkwell::values::BasicValueEnum<'ctx>,
    pub(super) size: u64,
    pub(super) elem_type: axle_ast::AxleType,
}

/// If `expr` is a `Binary { Range | RangeInclusive }`, return
/// `Some((left, right, inclusive))` so the caller can dispatch to
/// `codegen_for_of_range`.
pub(super) fn match_range_expr(
    expr: &axle_ast::Expression,
) -> Option<(&axle_ast::Expression, &axle_ast::Expression, bool)> {
    let ExpressionKind::Binary { left, op, right } = &expr.kind else {
        return None;
    };
    match op {
        axle_ast::expression::BinaryOp::Range => Some((left, right, false)),
        axle_ast::expression::BinaryOp::RangeInclusive => Some((left, right, true)),
        _ => None,
    }
}

/// Resolve the variable name a for-of loop binds to. For a destructure
/// pattern we use the placeholder label; the real bindings happen in
/// `bind_for_of_loop_variable`.
pub(super) fn resolve_for_pattern_name(pattern: &ForPattern) -> String {
    match pattern {
        ForPattern::Identifier(name) => name.clone(),
        ForPattern::Destructure(_) => labels::FOR_OF_DESTRUCTURE.to_string(),
    }
}

/// Decompose an `AxleType::Array` into `(element type, size)`. Errors
/// cleanly for dynamic-size arrays and for non-array types.
pub(super) fn decompose_array_type(
    ty: &axle_ast::AxleType,
) -> Result<(axle_ast::AxleType, u64), CodegenError> {
    match ty {
        axle_ast::AxleType::Array {
            element_type,
            size: Some(n),
        } => Ok(((**element_type).clone(), *n)),
        axle_ast::AxleType::Array { size: None, .. } => Err(CodegenError::Internal {
            message: error_messages::ERR_CANNOT_ITERATE_UNKNOWN_SIZE.to_string(),
        }),
        other => Err(CodegenError::Internal {
            message: format!("For-of can only iterate over arrays, got: {:?}", other),
        }),
    }
}

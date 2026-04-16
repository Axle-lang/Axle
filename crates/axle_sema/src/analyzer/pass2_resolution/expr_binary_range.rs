//! Binary range resolution: `..`, `..=`.
//!
//! Currently returns `Inferred` — the type system does not yet model a
//! `Range<T>` type; ranges are handled directly by loop codegen.

use crate::SemanticResult;
use axle_ast::{AxleType, Span};

/// Check a range operator.
///
/// TODO(Phase F): introduce `AxleType::Range(Box<AxleType>)` and return it
/// here instead of `Inferred`.
pub fn check(
    _left: &AxleType,
    _right: &AxleType,
    _span: Span,
) -> SemanticResult<AxleType> {
    Ok(AxleType::Inferred)
}

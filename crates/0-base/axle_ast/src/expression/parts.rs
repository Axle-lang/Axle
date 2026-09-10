//! Small auxiliary structs held by expression variants.
//!
//! - [`FieldInit`] is used by `ExpressionKind::StructInit`.
//! - [`StringPart`] is used by `ExpressionKind::StringInterpolation`.

use axle_diagnostics::Span;

use super::Expression;

#[derive(Debug, Clone)]
pub struct FieldInit {
    pub name: String,
    pub value: Expression,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StringPart {
    Literal(String),
    Expression(Box<Expression>),
}

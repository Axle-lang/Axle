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
    /// The source wrote `Vec3 { x }`, not `Vec3 { x: x }`. The two produce
    /// the same `value`, so only this tells them apart.
    pub shorthand: bool,
}

#[derive(Debug, Clone)]
pub enum StringPart {
    Literal(String),
    Expression(Box<Expression>),
}

//! Enum declarations and their variants.

use super::function::FunctionDecl;
use crate::expression::Expression;
use crate::types::AxleType;
use axle_diagnostics::Span;

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    /// Backing integer type controlling the tag width (`enum E : i32`).
    /// `None` defaults to `i32` at lowering.
    pub backing: Option<AxleType>,
    pub variants: Vec<EnumVariant>,
    /// Inherent methods declared in the enum body (`fn area(self) : i32 {…}`).
    /// A value type dispatched statically, mirroring the struct-body method
    /// path; the receiver is the enum value.
    pub methods: Vec<FunctionDecl>,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<AxleType>,
    /// Explicit discriminant initializer (`Red = 5`). `None` auto-increments
    /// from the previous variant (`prev + 1`, or `0` for the first).
    pub discriminant: Option<Expression>,
    pub span: Span,
}

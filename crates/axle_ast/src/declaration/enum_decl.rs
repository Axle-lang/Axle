//! Enum declarations and their variants.

use crate::types::AxleType;
use axle_diagnostics::Span;

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<EnumVariant>,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<AxleType>,
    pub span: Span,
}

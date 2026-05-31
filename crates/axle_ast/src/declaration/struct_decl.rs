//! Struct declarations and their fields.

use super::annotation::Annotation;
use super::function::FunctionDecl;
use super::variable::Mutability;
use super::{GenericParam, Visibility};
use crate::types::AxleType;
use axle_diagnostics::Span;

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub fields: Vec<StructField>,
    pub methods: Vec<FunctionDecl>,
    pub generic_params: Vec<GenericParam>,
    pub implements: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub name: String,
    pub field_type: AxleType,
    pub annotations: Vec<Annotation>,
    pub visibility: Visibility,
    pub is_shared: bool,
    pub mutability: Mutability,
    pub is_volatile: bool,
    /// `readonly` field — assignable only inside the owning class's
    /// constructor (on `this`); any other write is rejected by sema.
    pub is_readonly: bool,
    pub span: Span,
}

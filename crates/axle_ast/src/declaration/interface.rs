//! Interface declarations — methods-only abstract descriptors.

use super::function::{GenericParam, Parameter};
use crate::types::AxleType;
use axle_diagnostics::Span;

#[derive(Debug, Clone)]
pub struct InterfaceDecl {
    pub name: String,
    pub methods: Vec<InterfaceMethod>,
    pub generic_params: Vec<GenericParam>,
    /// Parent interfaces named after `extends`. Multiple parents
    /// are comma-separated (`interface X extends A, B { ... }`).
    /// Method inheritance from parents is **not yet** wired —
    /// today the field is captured for forward-compat and for
    /// `try-resources` / `Closeable` discovery.
    pub extends: Vec<AxleType>,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethod {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    /// Exception types that can be thrown (must be classes extending Exception).
    pub throws: Vec<AxleType>,
    pub span: Span,
}

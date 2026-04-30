//! Function declarations and their parameter / generic shapes.

use super::variable::OwnershipKind;
use crate::statement::Block;
use crate::types::AxleType;
use axle_diagnostics::Span;

#[derive(Debug, Clone)]
pub struct FunctionDecl {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    pub body: Block,
    /// Exception types that can be thrown (must be classes extending Exception).
    pub throws: Vec<AxleType>,
    pub is_synchronized: bool,
    pub is_async: bool,
    pub is_native: bool,
    pub generic_params: Vec<GenericParam>,
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    pub param_type: AxleType,
    pub ownership: OwnershipKind,
    pub span: Span,
    pub noalias: bool,
}

#[derive(Debug, Clone)]
pub struct GenericParam {
    pub name: String,
    pub constraints: Vec<String>,
    pub span: Span,
}

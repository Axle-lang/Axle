//! `impl TypeName { methods }` blocks that attach methods to an
//! existing type.

use super::function::FunctionDecl;
use axle_common::Span;

#[derive(Debug, Clone)]
pub struct ImplBlockDecl {
    pub type_name: String,
    pub methods: Vec<FunctionDecl>,
    pub span: Span,
}

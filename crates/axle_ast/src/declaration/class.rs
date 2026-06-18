//! Class declarations, their members, and constructors.

use super::function::{FunctionDecl, GenericParam, Parameter};
use super::struct_decl::StructField;
use crate::statement::Block;
use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    pub is_abstract: bool,
    pub base_class: Option<AxleType>,
    pub interfaces: Vec<AxleType>,
    pub members: Vec<ClassMember>,
    pub generic_params: Vec<GenericParam>,
    pub is_exception: bool,
}

#[derive(Debug, Clone)]
pub enum ClassMember {
    Field(StructField),
    Method(FunctionDecl),
    Constructor(ConstructorDecl),
    Destructor(Block),
}

#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    pub params: Vec<Parameter>,
    /// Exception types the constructor may raise, declared with the
    /// `! E1, E2` error set after the parameter list. A `new X(...)`
    /// expression propagates these to its caller exactly like a call.
    pub throws: Vec<AxleType>,
    pub body: Block,
}

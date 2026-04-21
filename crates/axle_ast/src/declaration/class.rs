//! Class declarations, their members, and constructors.

use super::function::{FunctionDecl, GenericParam, Parameter};
use super::struct_decl::StructField;
use crate::expression::Expression;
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
    pub body: Block,
    pub super_args: Option<Vec<Expression>>,
}

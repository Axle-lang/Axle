//! Variable declarations.
//!
//! `Mutability` and `OwnershipKind` moved to `axle_common::lang` in
//! vague 6 of the rearchitecture so `axle_codegen` (L3) can stamp
//! them on synthesised HIR nodes without reaching into `axle_ast` (L1).
//! Re-exported here for back-compat with existing call sites.

use crate::expression::Expression;
use crate::types::AxleType;
use axle_diagnostics::Span;

pub use axle_common::lang::{Mutability, OwnershipKind};

#[derive(Debug, Clone)]
pub struct VariableDecl {
    pub name: String,
    pub var_type: Option<AxleType>,
    pub initializer: Option<Expression>,
    pub mutability: Mutability,
    pub is_shared: bool,
    pub is_atomic: bool,
    pub is_volatile: bool,
    pub span: Span,
}

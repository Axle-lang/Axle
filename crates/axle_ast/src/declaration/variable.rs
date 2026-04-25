//! Variable declarations, mutability and ownership qualifiers.

use crate::expression::Expression;
use crate::types::AxleType;
use axle_diagnostics::Span;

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

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Mutability {
    /// `let`-declared or `var`-declared binding — writable.
    #[default]
    Mutable,
    /// `const`-declared binding — write attempts are rejected at
    /// sema (E0004).
    Const,
}

/// Ownership kind for function parameters.
///
/// Inferred from qualifier syntax: `mut<T>`, `own<T>`, `shared<T>`,
/// or default (Borrowed).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OwnershipKind {
    /// Default — read-only borrow, caller retains ownership.
    #[default]
    Borrowed,
    /// `mut<T>` — mutable borrow, caller retains ownership.
    Mutable,
    /// `own<T>` — ownership transfer, caller loses variable after call.
    Owned,
    /// `shared<T>` — reference-counted, multi-accessor.
    Shared,
}

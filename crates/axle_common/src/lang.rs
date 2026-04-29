//! Cross-phase language primitives — mutability, ownership.
//!
//! These enums describe *language semantics* that every phase
//! (parser, AST, HIR, sema, codegen) consumes. Living in `axle_common`
//! (L1) avoids the layer violation where `axle_codegen` would have to
//! reach into `axle_ast` to read a `Mutability` flag stamped on a
//! `HirGlobal` (cf. `AXLE_REARCHITECTURE.md` §2.1 / vague 6).
//!
//! Vague 6 of the rearchitecture moved them here from
//! `axle_ast::declaration::variable`. `axle_ast` re-exports them so
//! existing call sites continue to compile.

/// Mutability qualifier on variable / parameter bindings.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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

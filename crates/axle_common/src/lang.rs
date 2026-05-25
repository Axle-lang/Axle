//! Cross-phase language primitives — mutability, ownership.
//!
//! These enums describe *language semantics* that every phase
//! (parser, AST, HIR, sema, codegen) consumes. Living in `axle_common`
//! (L1) avoids the layer violation where `axle_codegen` would have to
//! reach into `axle_ast` to read a `Mutability` flag stamped on a
//! `HirGlobal`.
//!
//! They were moved here from `axle_ast::declaration::variable`;
//! `axle_ast` re-exports them so existing call sites continue to compile.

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
/// Inferred from the prefix-keyword syntax in the param list:
/// `mut name: T`, `own name: T`, or default (`name: T` = Borrowed).
/// The three variants share the same machine representation; only
/// the calling-convention contract differs. Refcounted handles are
/// not an ownership kind — they are the `Shared<T>` type wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OwnershipKind {
    /// Default — read-only borrow, caller retains ownership.
    #[default]
    Borrowed,
    /// `mut name: T` — mutable borrow, caller retains ownership.
    Mutable,
    /// `own name: T` — ownership transfer, caller loses variable
    /// after the call.
    Owned,
}

impl OwnershipKind {
    /// `true` when the callee may retain the argument past return.
    ///
    /// Used by escape analysis to decide whether a heap allocation
    /// passed in this parameter slot can be stack-promoted at the
    /// caller. `Borrowed` and `Mutable` are guaranteed to release
    /// the reference before the callee returns ; `Owned` may park
    /// the value in a long-lived container.
    pub fn retains_argument(self) -> bool {
        matches!(self, OwnershipKind::Owned)
    }
}


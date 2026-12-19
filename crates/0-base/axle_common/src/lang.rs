//! Cross-phase language primitives — mutability, ownership, visibility, enum
//! tags, what a fresh buffer holds.
//!
//! These enums describe *language semantics* that every phase
//! (parser, AST, HIR, sema, codegen) consumes. Living in `axle_common`
//! (L1) avoids the layer violation where `axle_codegen` would have to
//! reach into `axle_ast` to read a `Mutability` flag stamped on a
//! `HirGlobal`.
//!
//! `axle_ast` re-exports them, so a call site may name either module.

use std::fmt::{self, Display, Formatter};

/// The discriminant an `enum` variant with no `= value` takes, given the
/// previous variant's.
///
/// Two folds run this rule over the same source: sema's enum lowering, for the
/// module that declares the enum, and the stdlib build's export, for the
/// siblings that synthesise it from metadata. They agree only while the rule
/// is one rule, so it is written once here rather than twice in lock-step;
/// `enum_tags_lockstep` holds the two folds to the same answer at the top
/// edge, which is where two spellings of a successor diverge first.
///
/// The fold runs at `i128`, wider than any backing type, so a variant pinned
/// at the top of its own type hands its successor a value that does not fit
/// and is *reported* out of range. Saturating rather than wrapping is what
/// keeps the fold's own edge from turning that report into a silent
/// `i128::MIN`.
pub fn next_enum_discriminant(previous: i128) -> i128 {
    previous.saturating_add(1)
}

/// What the data region of a fresh `new T[n]` holds when the allocation returns.
///
/// One type for the whole pipeline: the parser records the form the program
/// wrote (`new T[n]` or `new unzeroed T[n]`), sema stamps the same type on the
/// `HirNewArray` and may relax it, and codegen reads it. It is the
/// program-level fact behind the `Zeroed` / `Unzeroed` flavour of the heap
/// tiers of `HirAllocStrategy`, which `alloc_routing` derives from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum DataInit {
    /// Every byte reads zero. A slot nobody wrote is a null, so the scope-exit
    /// walk over an owning-element buffer releases nothing for it, and a read
    /// sees `0`. The default: the direction that cannot expose garbage, at the
    /// price of a clearing pass that a proof may remove.
    #[default]
    Zeroed,
    /// The allocator's bytes stand. Either the program wrote
    /// `unsafe { new unzeroed T[n] }` and promises each slot is written before it
    /// is read, or sema proved as much for a loop that fills the whole buffer
    /// (`unzeroed_alloc`). Sema zeroes the buffer anyway when its element owns
    /// something a stale slot could release.
    Unzeroed,
}

/// Whether a binding's name may be re-bound — assignability, not the
/// mutability of what it holds.
///
/// Writing a field, an element or through a `mut self` method is allowed
/// through either kind of local; what a callee may write through a parameter
/// is the parameter's [`OwnershipKind`], a separate axis.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mutability {
    /// A `var` binding, re-bound by the body. Every parameter and `self` carry
    /// it too, so that an analysis reasoning from it stays conservative
    /// about them; refusing to re-bind a parameter is sema's own check.
    #[default]
    Mutable,
    /// A `let` binding — re-binding it is rejected at sema (E0004). A scalar
    /// has nothing to write but itself, so a scalar `let` never changes and
    /// sema carries its inferred range across the whole scope.
    Immutable,
}

impl Mutability {
    /// The keyword a local of this kind is declared with.
    pub fn binding_keyword(&self) -> &'static str {
        match self {
            Mutability::Mutable => "var",
            Mutability::Immutable => "let",
        }
    }
}

/// Ownership kind for function parameters.
///
/// Inferred from the prefix-keyword syntax in the param list:
/// `mut name: T`, `own name: T`, or default (`name: T` = Borrowed).
/// For a class, an exception or a trait the three variants share one
/// machine representation and only the calling-convention contract differs;
/// a struct under `Mutable` is passed by address and under the others by
/// value. Refcounted handles are not an ownership kind — they are the
/// `Shared<T>` type wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum OwnershipKind {
    /// Default — a borrow, read-only by contract (enforced for the receiver,
    /// not for an ordinary parameter), caller retains ownership.
    #[default]
    Borrowed,
    /// `mut name: T` — mutable borrow, caller retains ownership.
    Mutable,
    /// `own name: T` — ownership transfer, caller loses variable
    /// after the call.
    Owned,
}

impl OwnershipKind {
    /// `true` when the callee may retain the argument past return
    /// **under the synchronous calling convention**.
    ///
    /// Used by escape analysis to decide whether a heap allocation
    /// passed in this parameter slot can be stack-promoted at the
    /// caller. For a synchronous callee, `Borrowed` and `Mutable`
    /// release the reference before the callee returns, whereas
    /// `Owned` may park the value in a long-lived container.
    ///
    /// This convention does not hold for an `async` callee: every
    /// argument is moved into a heap coroutine frame owned by the
    /// caller's `Future`, so it is retained regardless of ownership.
    /// The escape passes account for that on their own, keeping the
    /// callee of an `async` function out of promotion; this method stays
    /// the pure ownership-convention predicate.
    pub fn retains_argument(self) -> bool {
        matches!(self, OwnershipKind::Owned)
    }

    /// Whether a body declaring `self` as its convention honours a caller that
    /// holds to `contract` — the question a trait implementation answers for
    /// each parameter and its receiver, since a call through the trait trusts
    /// the contract while the body that runs is the class's.
    ///
    /// Equal conventions honour each other. A read-only body also honours a
    /// `mut` contract: it writes nothing the caller allowed it to write. Every
    /// other pair breaks the call: a body that writes a borrow the caller kept
    /// read-only, one that releases a value the caller still owns (a
    /// use-after-free), or one that never releases a value handed over to it
    /// (a leak).
    pub fn honours(self, contract: OwnershipKind) -> bool {
        match (contract, self) {
            (OwnershipKind::Borrowed, OwnershipKind::Borrowed)
            | (OwnershipKind::Mutable, OwnershipKind::Mutable)
            | (OwnershipKind::Mutable, OwnershipKind::Borrowed)
            | (OwnershipKind::Owned, OwnershipKind::Owned) => true,
            (OwnershipKind::Borrowed, OwnershipKind::Mutable)
            | (OwnershipKind::Borrowed, OwnershipKind::Owned)
            | (OwnershipKind::Mutable, OwnershipKind::Owned)
            | (OwnershipKind::Owned, OwnershipKind::Borrowed)
            | (OwnershipKind::Owned, OwnershipKind::Mutable) => false,
        }
    }
}

/// Fully-qualified names of stdlib-defined exception classes.
///
/// The runtime (`axle_runtime`) and the native stdlib shims
/// (`axle_stdlib/native/*`) raise exceptions by name; centralising the
/// spellings here — in `axle_common` (L1 shared constants, R-04) rather
/// than in `axle_hir` (L1 domain) — keeps the Rust side and the
/// compiler side in lockstep without the runtime/stdlib having to depend
/// on the HIR crate.
pub mod exception_name {
    /// Root exception class. The bound variable of an inline
    /// `catch` and the common base of a multi-catch `X | Y` both
    /// resolve to it (the only fields/methods guaranteed across every
    /// union member). Unlike the `std/lang::*` leaves it is referred to
    /// by its bare name in the catch / catch-expr lowerings.
    pub const BASE: &str = "Exception";

    pub const IO_EXCEPTION: &str = "std/lang::IOException";
    pub const FILE_NOT_FOUND: &str = "std/lang::FileNotFoundException";
    pub const PARSE_EXCEPTION: &str = "std/lang::ParseException";
    pub const INDEX_OUT_OF_BOUNDS: &str = "std/lang::IndexOutOfBoundsException";
    pub const ILLEGAL_ARGUMENT: &str = "std/lang::IllegalArgumentException";
    pub const NULL_POINTER: &str = "std/lang::NullPointerException";
    pub const ARITHMETIC: &str = "std/lang::ArithmeticException";
    pub const NO_SUCH_ELEMENT: &str = "std/lang::NoSuchElementException";
    pub const UNSUPPORTED_OPERATION: &str = "std/lang::UnsupportedOperationException";
    pub const ILLEGAL_STATE: &str = "std/lang::IllegalStateException";
    pub const TIMEOUT: &str = "std/lang::TimeoutException";
    pub const INTERRUPTED: &str = "std/lang::InterruptedException";

    /// The leaf of a possibly module-qualified exception name —
    /// `"std/lang::IOException"` and `"IOException"` both give `"IOException"`.
    ///
    /// The constants above are qualified while codegen registers a class under
    /// its short name, so every crossing between the two spellings goes
    /// through here: a copy that drifted would be a `catch` that silently never
    /// matches.
    #[must_use]
    pub fn short(name: &str) -> &str {
        name.rsplit_once("::").map_or(name, |(_, leaf)| leaf)
    }
}

/// How far a declaration reaches.
///
/// Four of the five name a **place**, nested: the declaring class, its
/// file, its crate, everywhere. [`Visibility::Derived`] is the one that
/// names a set of *types* instead — the declaring type and everything
/// that derives from it, whether by extending a class or implementing a
/// trait — so it is not comparable with `File` or `Crate`.
///
/// The absence of a marker is [`Visibility::Private`]: the smallest scope
/// that encloses the declaration — its class for a member, its file for a
/// top-level item.
///
/// `pub(derived)` grants nothing to the file or the crate. A neighbour
/// that should see it too is `pub(file)` or `pub(crate)`, written as
/// well and read as such.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Visibility {
    /// No marker — the smallest scope enclosing the declaration.
    #[default]
    Private,
    /// `pub(derived)` — the declaring type and its derivations.
    Derived,
    /// `pub(file)` — every declaration in the same file.
    File,
    /// `pub(crate)` — every file of the declaring crate.
    Crate,
    /// `pub` — everywhere, other crates included.
    Public,
}

impl Visibility {
    /// Whether this item crosses the boundary of the **crate** that
    /// declares it — `pub`, and nothing else. The one place that answers
    /// it, so no consumer re-spells the comparison and drifts from what
    /// the keyword means.
    pub fn is_exported(self) -> bool {
        matches!(self, Visibility::Public)
    }

    /// The keyword an author writes for this rung, or `None` for the one
    /// that has none — the absence of a marker *is* how `Private` is
    /// spelled. Anything that re-emits source reads it here, so a rung
    /// added to the ladder cannot be silently dropped by a printer that
    /// only knew about `pub`.
    pub fn marker(self) -> Option<&'static str> {
        match self {
            Visibility::Private => None,
            Visibility::Derived => Some("pub(derived)"),
            Visibility::File => Some("pub(file)"),
            Visibility::Crate => Some("pub(crate)"),
            Visibility::Public => Some("pub"),
        }
    }
}

impl Display for Visibility {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        // The source spelling, so a diagnostic quotes what the author would write
        // to change the answer. The unmarked rung has none, and saying so beats
        // naming a `private` keyword the language does not have.
        let s = match self {
            Visibility::Private => "unmarked",
            Visibility::Derived => "pub(derived)",
            Visibility::File => "pub(file)",
            Visibility::Crate => "pub(crate)",
            Visibility::Public => "pub",
        };
        f.write_str(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The escape passes stack-promote a caller allocation only when the
    /// callee cannot retain it: exactly the `own` slot may. An inversion
    /// here silently turns retained heap objects into dangling stack
    /// slots.
    #[test]
    fn test_retains_argument_only_for_owned() {
        assert!(OwnershipKind::Owned.retains_argument());
        assert!(!OwnershipKind::Borrowed.retains_argument());
        assert!(!OwnershipKind::Mutable.retains_argument());
    }

    #[test]
    fn test_defaults_are_the_unannotated_spellings() {
        assert_eq!(Mutability::default(), Mutability::Mutable);
        assert_eq!(OwnershipKind::default(), OwnershipKind::Borrowed);
    }
}

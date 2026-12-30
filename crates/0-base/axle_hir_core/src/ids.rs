//! Typed identifier newtypes used throughout the HIR.
//!
//! HIR references everything through specific ID types rather than
//! ambiguous `u32` / `String` values. This makes it impossible to
//! pass a `FunctionId` where a `TypeId` was expected, and gives
//! each domain its own address space.
//!
//! All but `CleanupSetId`, an optional non-zero one, are declared by `id!`: a
//! `number` handed out by a minter, which is also a position in the table of the
//! `HirProgram` the id belongs to (functions, types, locals, etc.). They
//! deliberately don't carry a pointer or borrow so HIR nodes stay Clone-friendly.
//!
//! `NodeId` and `SourceId` are **not** redefined here: the first is
//! `axle_common`'s, the second `axle_diagnostics`'.

use std::num::NonZeroU32;

/// Declares the ids of one domain: a number no other domain's id can stand for.
///
/// The number is serialised bare and printed as `TypeId(3)`, so neither the stdlib
/// metadata nor a dump shows the field.
macro_rules! id {
    ($(#[$attribute:meta])* $name:ident) => {
        $(#[$attribute])*
        #[derive(
            Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name {
            number: u32,
        }

        impl $name {
            pub const fn new(number: u32) -> Self {
                Self { number }
            }

            /// This id as a position in the table it was minted from, or in a table
            /// parallel to it.
            pub const fn index(self) -> usize {
                self.number as usize
            }
        }

        /// The one way out of the type, for a place that cannot hold it: a constant of
        /// the emitted program, a hash, a key of a kernel that knows no HIR.
        impl From<$name> for u32 {
            fn from(id: $name) -> u32 {
                id.number
            }
        }

        /// The number alone, for a generated name or a dump that says the domain itself.
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.number.fmt(f)
            }
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.number).finish()
            }
        }
    };
}

pub(crate) use id;

id! {
    /// Identifier of a crate (a single `axle.toml` package) participating in
    /// a build. In a single-crate build every HIR item carries
    /// [`CrateId::ROOT`]; a multi-crate workspace assigns each member its own
    /// id so two crates that declare the same bare name (`fn add`, `struct
    /// Point`) stay distinct through name resolution and symbol mangling.
    #[derive(Default)]
    CrateId
}

impl CrateId {
    /// The default crate id — the sole crate of a single-crate build, to
    /// which every `HirFunction` built before workspace resolution
    /// belongs. In a multi-crate workspace ids are assigned in
    /// dependency-first order (so dependencies carry smaller ids than
    /// their dependents); the build's entry crate is identified
    /// explicitly by the resolver, not by this constant.
    pub const ROOT: CrateId = CrateId::new(0);
}

id! {
    /// Identifier of a user-defined type (`struct`, `class`, `trait`,
    /// `enum`, alias) within a `HirProgram`.
    ///
    /// `TypeId` deliberately does **not** derive `Default`: `TypeId(0)` is
    /// the reserved "unresolved" sentinel (CONV-025), so a silent
    /// `..Default::default()` that left a `TypeId` field at `0` would
    /// smuggle the sentinel past the watchdog. Every `TypeId` must be
    /// resolved through the naming table / stdlib metadata.
    TypeId
}

/// Identifies one exact set of unwind cleanups within a function.
///
/// Minted by the pass that builds the list (`drop_insertion`), read by codegen
/// to emit **one** unwind arm per set instead of one per raising site: two
/// sites carrying the same id replay the same statements and can branch to the
/// same block.
///
/// `None` is *unshareable* — the list was never interned, was edited apart from
/// its twins, or holds a statement no two sites may share (a `defer` body is
/// user code the next site would run against its own frame). An unshareable set
/// gets an arm of its own, so the absent answer is the conservative one: it
/// costs a copy of the arm and cannot produce a wrong share.
///
/// A `NonZeroU32` rather than a `u32` sentinel, so "an id no set carries" is
/// not a value a minter can hand out by accident.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CleanupSetId {
    rank: Option<NonZeroU32>,
}

impl CleanupSetId {
    /// The id of a set codegen must emit per site.
    pub const UNSHAREABLE: CleanupSetId = CleanupSetId { rank: None };

    /// The id of the set `n`-th interned, `n` counting from one. A zero `n`
    /// yields [`Self::UNSHAREABLE`]: a numbering slip then costs a copy of the
    /// unwind arm and never a wrong share.
    pub fn shared(n: u32) -> Self {
        Self {
            rank: NonZeroU32::new(n),
        }
    }

    /// Whether two sites carrying this id may branch to one unwind arm.
    pub fn is_shared(self) -> bool {
        self.rank.is_some()
    }
}

id! {
    /// Identifier of a local binding (`let x = …`) within a
    /// `HirFunction`.
    #[derive(Default)]
    LocalId
}

impl From<u32> for LocalId {
    /// The `From<u32>` the generic `IdAllocator<LocalId>` mints through, so a
    /// per-function local minter is the shared checked allocator, not an
    /// open-coded `next_local += 1`.
    fn from(id: u32) -> Self {
        Self::new(id)
    }
}

id! {
    /// Identifier of a function parameter within a `HirFunction`.
    #[derive(Default)]
    ParamId
}

impl From<u32> for ParamId {
    /// The `From<u32>` the generic `IdAllocator<ParamId>` mints through, so a
    /// per-function param minter is the shared checked allocator, not an
    /// open-coded `next_param += 1`.
    fn from(id: u32) -> Self {
        Self::new(id)
    }
}

id! {
    /// Identifier of a top-level function in a `HirProgram`.
    #[derive(Default)]
    FunctionId
}

id! {
    /// Identifier of a method declared on a class/trait. Scoped to
    /// its owner [`TypeId`], so the same `MethodId` value is legal on
    /// two different classes.
    #[derive(Default)]
    MethodId
}

id! {
    /// Stable identifier for a HIR expression node. Separate from `NodeId`
    /// (which is assigned by the parser on the AST) so that HIR nodes
    /// synthesised by sema (constructors, desugared string interpolation, …)
    /// have their own id space.
    ///
    /// **Uniqueness is a contract, not a convenience.** Ten
    /// `HashMap<HirNodeId, _>` / `HashSet<HirNodeId>` tables on
    /// `HirProgram` key a proven fact by node identity — a discharged
    /// bounds guard, a suppressed assume, an inlined ctor site, a call's unwind
    /// cleanups. Two live nodes sharing one id make every one of those tables
    /// answer one node's question with the other's fact. `duplicate_node_ids`
    /// proves the contract holds on a given program.
    #[derive(Default)]
    HirNodeId
}

impl HirNodeId {
    /// The id of a node built **outside** lowering — a hand-assembled test
    /// tree, a transient placeholder swapped in behind a `mem::replace`.
    ///
    /// Reserved: no minter ever hands it out ([`Self::FIRST`] is the lowest
    /// value a program's allocator issues), so it collides with no lowered
    /// node. It is correspondingly **never a table key**: a synthetic node
    /// carries no stamped fact, and entering it into an id-keyed table would
    /// hand that fact to every other synthetic node at once. Equal to
    /// `HirNodeId::default()`, so a defaulted field lands here rather than on
    /// a live node.
    pub const SYNTHETIC: HirNodeId = HirNodeId::new(0);

    /// The lowest id a node-id minter hands out. Every allocator seeded for a
    /// program starts here, which is what keeps [`Self::SYNTHETIC`] outside
    /// the minted space.
    pub const FIRST: HirNodeId = HirNodeId::new(1);

    /// Whether this id names one node, so a fact may be filed against it.
    ///
    /// The answer is no for exactly [`Self::SYNTHETIC`], and its own doc says
    /// why: every node no minter issued carries it, so an entry under that key
    /// answers for all of them at once. The predicate lives here rather than at
    /// each table because the invariant is this type's, and a table that spells
    /// its own version of it is free to spell a different one.
    ///
    /// Ask it at the *recorder*, not at the reader: a fact refused costs
    /// whatever the fact bought, and a fact kept costs whatever reading it
    /// wrongly does — for `nonneg_values`, a bounds check removed from a node
    /// nothing proved.
    pub const fn names_one_node(self) -> bool {
        self.number != Self::SYNTHETIC.number
    }
}

impl From<u32> for HirNodeId {
    /// The `From<u32>` the generic `IdAllocator<HirNodeId>` mints through.
    fn from(id: u32) -> Self {
        Self::new(id)
    }
}

id! {
    /// Identifier of an interned string literal stored on the
    /// `HirProgram`. Lets HIR nodes stay Copy-friendly for
    /// lookups.
    #[derive(Default)]
    StringId
}

id! {
    /// Identifier of an arena scope. Scopes nest; the drop ordering is
    /// computed by Pass 6 (memory analysis).
    #[derive(Default)]
    ArenaId
}

impl ArenaId {
    /// The one arena every function owns: codegen bumps a single per-frame arena
    /// and ignores the id, so this is the only value a node carries.
    pub const FRAME: ArenaId = ArenaId::new(0);
}

id! {
    /// Identifier of a built-in function (`print`, `println`, `exit`,
    /// `sleep`, `now`, `spawn`, …). Resolved to the FFI declaration by
    /// codegen.
    #[derive(Default)]
    BuiltinId
}

id! {
    /// Identifier of an imported symbol — resolved at link time rather
    /// than during codegen.
    #[derive(Default)]
    ImportId
}

id! {
    /// Identifier of a top-level `let` / `const` global variable. Used
    /// by `HirExprKind::Global`. The numeric value is the
    /// index into the naming table populated by `preregister_ids`.
    #[derive(Default)]
    GlobalId
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newtypes_are_copy_eq_ord() {
        let a = FunctionId::new(0);
        let b = FunctionId::new(1);
        assert_ne!(a, b);
        assert!(a < b);
        let a2 = a;
        assert_eq!(a, a2);
    }

    /// The reserved sentinel sits strictly below the first mintable id, and
    /// a defaulted `HirNodeId` lands on it — the two properties that keep a
    /// hand-built node from colliding with a lowered one.
    #[test]
    fn test_hir_node_id_synthetic_is_below_first_and_is_the_default() {
        assert_eq!(HirNodeId::SYNTHETIC, HirNodeId::default());
        assert!(HirNodeId::SYNTHETIC < HirNodeId::FIRST);
        assert_eq!(HirNodeId::FIRST, HirNodeId::new(1));
    }

    #[test]
    fn newtypes_are_distinct_types() {
        // Compile-time check: different id newtypes are not
        // assignable to each other. Uncommenting should fail to
        // compile:
        //   let _: TypeId = FunctionId::new(0);
        let _t = TypeId::new(0);
        let _f = FunctionId::new(0);
    }
}

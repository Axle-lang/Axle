//! Typed identifier newtypes used throughout the HIR.
//!
//! HIR references everything through specific ID types rather than
//! ambiguous `u32` / `String` values. This makes it impossible to
//! pass a `FunctionId` where a `TypeId` was expected, and gives
//! each domain its own address space.
//!
//! All of these are plain `u32` newtypes — they're indices into their
//! respective tables on the `HirProgram` (functions, types, locals,
//! etc.). They deliberately don't carry a pointer or borrow so HIR
//! nodes stay Clone-friendly.
//!
//! `NodeId` and `SourceId` are **not** redefined here — they already
//! live in `axle_common` and are re-exported by the HIR crate.

use std::num::NonZeroU32;

/// Identifier of a crate (a single `axle.toml` package) participating in
/// a build. In a single-crate build every HIR item carries
/// [`CrateId::ROOT`]; a multi-crate workspace assigns each member its own
/// id so two crates that declare the same bare name (`fn add`, `struct
/// Point`) stay distinct through name resolution and symbol mangling.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct CrateId(pub u32);

impl CrateId {
    /// The default crate id — the sole crate of a single-crate build, to
    /// which every `HirFunction` built before workspace resolution
    /// belongs. In a multi-crate workspace ids are assigned in
    /// dependency-first order (so dependencies carry smaller ids than
    /// their dependents); the build's entry crate is identified
    /// explicitly by the resolver, not by this constant.
    pub const ROOT: CrateId = CrateId(0);

    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a user-defined type (`struct`, `class`, `trait`,
/// `enum`, alias) within a [`crate::HirProgram`].
///
/// `TypeId` deliberately does **not** derive `Default`: `TypeId(0)` is
/// the reserved "unresolved" sentinel (CONV-025), so a silent
/// `..Default::default()` that left a `TypeId` field at `0` would
/// smuggle the sentinel past the watchdog. Every `TypeId` must be
/// resolved through the naming table / stdlib metadata.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct TypeId(pub u32);

impl TypeId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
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
pub struct CleanupSetId(Option<NonZeroU32>);

impl CleanupSetId {
    /// The id of a set codegen must emit per site.
    pub const UNSHAREABLE: CleanupSetId = CleanupSetId(None);

    /// The id of the set `n`-th interned, `n` counting from one. A zero `n`
    /// yields [`Self::UNSHAREABLE`]: a numbering slip then costs a copy of the
    /// unwind arm and never a wrong share.
    pub fn shared(n: u32) -> Self {
        Self(NonZeroU32::new(n))
    }

    /// Whether two sites carrying this id may branch to one unwind arm.
    pub fn is_shared(self) -> bool {
        self.0.is_some()
    }
}

/// Identifier of a local binding (`let x = …`) within a
/// [`crate::HirFunction`].
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct LocalId(pub u32);

impl LocalId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

impl From<u32> for LocalId {
    /// The `From<u32>` the generic `IdAllocator<LocalId>` mints through, so a
    /// per-function local minter is the shared checked allocator, not an
    /// open-coded `next_local += 1`.
    fn from(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a function parameter within a [`crate::HirFunction`].
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct ParamId(pub u32);

impl ParamId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

impl From<u32> for ParamId {
    /// The `From<u32>` the generic `IdAllocator<ParamId>` mints through, so a
    /// per-function param minter is the shared checked allocator, not an
    /// open-coded `next_param += 1`.
    fn from(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a top-level function in a [`crate::HirProgram`].
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct FunctionId(pub u32);

impl FunctionId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// This id as a position in `HirProgram::functions`, which is what it is:
    /// `push_function` mints the id from the vector's length. Written as a
    /// method so a consumer indexing a parallel table — a codegen unit's body
    /// roles, a per-function side vector — says which table it means rather
    /// than spelling `id.0 as usize` at the site.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Identifier of a method declared on a class/trait. Scoped to
/// its owner [`TypeId`], so the same `MethodId` value is legal on
/// two different classes.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct MethodId(pub u32);

impl MethodId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Stable identifier for a HIR expression node. Separate from `NodeId`
/// (which is assigned by the parser on the AST) so that HIR nodes
/// synthesised by sema (constructors, desugared string interpolation, …)
/// have their own id space.
///
/// **Uniqueness is a contract, not a convenience.** Ten
/// `HashMap<HirNodeId, _>` / `HashSet<HirNodeId>` tables on
/// [`crate::HirProgram`] key a proven fact by node identity — a discharged
/// bounds guard, a suppressed assume, an inlined ctor site, a call's unwind
/// cleanups. Two live nodes sharing one id make every one of those tables
/// answer one node's question with the other's fact. `duplicate_node_ids`
/// ([`crate::duplicate_node_ids`]) is the interrogation that proves the
/// contract holds on a given program.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct HirNodeId(pub u32);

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
    pub const SYNTHETIC: HirNodeId = HirNodeId(0);

    /// The lowest id a node-id minter hands out. Every allocator seeded for a
    /// program starts here, which is what keeps [`Self::SYNTHETIC`] outside
    /// the minted space.
    pub const FIRST: HirNodeId = HirNodeId(1);

    pub const fn new(id: u32) -> Self {
        Self(id)
    }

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
        self.0 != Self::SYNTHETIC.0
    }
}

impl From<u32> for HirNodeId {
    /// The `From<u32>` the generic `IdAllocator<HirNodeId>` mints through.
    fn from(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of an interned string literal stored on the
/// [`crate::HirProgram`]. Lets HIR nodes stay Copy-friendly for
/// lookups.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct StringId(pub u32);

impl StringId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of an arena scope. Scopes nest; the drop ordering is
/// computed by Pass 6 (memory analysis).
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct ArenaId(pub u32);

impl ArenaId {
    /// The one arena every function owns: codegen bumps a single per-frame arena
    /// and ignores the id, so this is the only value a node carries.
    pub const FRAME: ArenaId = ArenaId(0);

    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a built-in function (`print`, `println`, `exit`,
/// `sleep`, `now`, `spawn`, …). Resolved to the FFI declaration by
/// codegen.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct BuiltinId(pub u32);

impl BuiltinId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of an imported symbol — resolved at link time rather
/// than during codegen.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct ImportId(pub u32);

impl ImportId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a lambda expression's body. Bodies are stored
/// separately on [`crate::HirProgram`] so a `Lambda` expression
/// stays Copy-friendly.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct LambdaId(pub u32);

impl LambdaId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a top-level `let` / `const` global variable. Used
/// by [`crate::HirExprKind::Global`]. The numeric value is the
/// index into the naming table populated by `preregister_ids`.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct GlobalId(pub u32);

impl GlobalId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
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

//! Class-hierarchy walks on [`HirProgram`].
//!
//! The `base`-chain traversal every inheritance query builds on. Kept
//! beside the read-side accessors in [`crate::program::query::queries`] (which owns the
//! single-step [`HirProgram::class_base`]) but split out so neither file
//! carries the other's bulk.

use axle_common::limits;
use axle_hir_core::ids::TypeId;

use axle_hir_core::ty::hierarchy::{walk_chain, Chain};

use crate::program::HirProgram;
use crate::program::HirTypeDef;

/// One step up the `base` chain, over the type table alone.
///
/// The slice-shaped sibling of [`HirProgram::class_base`], for the callers
/// that hold only `&[(TypeId, HirTypeDef)]` (the late `ReturnTypeChecker`,
/// `assignability`). `Exception` answers like `Class`: both carry a base, and
/// a walk that recognised only one of them would stop early on an exception
/// hierarchy and report it as a root.
pub fn class_base_of(types: &[(TypeId, HirTypeDef)], id: TypeId) -> Option<TypeId> {
    match types.get(id.0 as usize)?.1 {
        HirTypeDef::Class { base, .. } | HirTypeDef::Exception { base, .. } => base,
        HirTypeDef::Struct { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => None,
    }
}

/// Walk `id`'s `base` chain over the type table alone, most-derived first.
///
/// The one definition of the walk: [`HirProgram::base_chain`] delegates here,
/// so a caller holding a program and a caller holding a slice cannot disagree
/// about where a chain ends.
///
/// **Bounded by construction.** The chain stops at `MAX_INHERITANCE_DEPTH`,
/// and that cap is not decoration: a cyclic hierarchy is diagnosed by E0032
/// but the `base` link is *not* cut, and lowering runs over the program
/// anyway. An unbounded walk therefore hangs the compiler with the diagnostic
/// already in hand. A stray id ends the chain rather than panicking, because
/// each step is a bounds-checked lookup.
pub fn base_chain_of(types: &[(TypeId, HirTypeDef)], id: TypeId) -> Vec<TypeId> {
    base_chain_walk(types, id).seen().to_vec()
}

/// The same walk, with **why it stopped** kept.
///
/// [`base_chain_of`] drops the ending because most callers only want the
/// levels. A caller that must tell a root from a cycle — a hierarchy check
/// naming the class a cycle closes onto, or one that must not conclude from
/// an incomplete chain — reads the [`Chain`] instead.
pub fn base_chain_walk(types: &[(TypeId, HirTypeDef)], id: TypeId) -> Chain<TypeId> {
    walk_chain(id, limits::MAX_INHERITANCE_DEPTH as u32, |cur| {
        class_base_of(types, cur)
    })
}

impl HirProgram {
    /// Walk `id`'s `base` chain, most-derived first. Yields `id`,
    /// then its immediate parent, then its grandparent, … Stops at
    /// the first non-class or at `MAX_INHERITANCE_DEPTH` (guard
    /// against a malformed cyclic chain).
    pub fn base_chain(&self, id: TypeId) -> impl Iterator<Item = TypeId> + '_ {
        base_chain_of(&self.types, id).into_iter()
    }

    /// `id`'s ancestors, nearest first — the chain **without `id`**.
    ///
    /// What the walk reached. Use it to consume the levels that are there;
    /// [`Self::all_ancestors`] is the one whose answer turns on a level being
    /// absent.
    pub fn ancestors(&self, id: TypeId) -> impl Iterator<Item = TypeId> + '_ {
        base_chain_walk(&self.types, id)
            .beyond_start()
            .to_vec()
            .into_iter()
    }

    /// `id`'s ancestors, or `None` when the walk was cut short.
    ///
    /// For the callers whose answer is "no ancestor declares this" — an
    /// inherited constructor that is not there, a method nobody overrides. A
    /// truncated chain cannot support that: it proves nothing about the levels
    /// it never reached.
    ///
    /// A chain is cut short by a cycle or by `MAX_INHERITANCE_DEPTH`. E0032
    /// reports both and does **not** sever the `base` link, so lowering runs
    /// over the same unbroken chain afterwards — this is reachable on a program
    /// already being rejected, and the `None` keeps a second, wrong diagnostic
    /// off it.
    pub fn all_ancestors(&self, id: TypeId) -> Option<Vec<TypeId>> {
        let chain = base_chain_walk(&self.types, id);
        chain.complete()?;
        Some(chain.beyond_start().to_vec())
    }

    /// Whether one object may be held as an `a` by one name and as a `b` by
    /// another: the two are one class, or one descends from the other.
    ///
    /// A field store typed against `a` reaches the slot at the same flattened
    /// index in every object a `b` name may hold only then, since a subclass
    /// lays out its bases' fields first. Two unrelated classes share no
    /// object, so a store into one leaves every field of the other alone.
    ///
    /// | `a`, `b` | One object? |
    /// |---|---|
    /// | the same type | yes |
    /// | two classes or exceptions | when one is the other's ancestor |
    /// | a struct or an enum, and any other type, a trait included | no: a value is copied, into a trait-typed name too, never shared with another type's storage |
    /// | a trait, an alias, or an id this program does not hold, and a class | yes: a trait-typed name may hold any implementer, whatever its bases |
    ///
    /// A base chain the walk cut short proves nothing about the levels it
    /// missed, and answers yes.
    pub fn may_be_one_object(&self, a: TypeId, b: TypeId) -> bool {
        if a == b {
            return true;
        }
        match (self.storage_of(a), self.storage_of(b)) {
            (TypeStorage::Object, TypeStorage::Object) => {
                match (self.all_ancestors(a), self.all_ancestors(b)) {
                    (Some(above_a), Some(above_b)) => above_a.contains(&b) || above_b.contains(&a),
                    (None, _) | (_, None) => true,
                }
            }
            (TypeStorage::Value, _) | (_, TypeStorage::Value) => false,
            (TypeStorage::Undecided, _) | (_, TypeStorage::Undecided) => true,
        }
    }

    /// How the instances of `id` are stored, for [`Self::may_be_one_object`].
    fn storage_of(&self, id: TypeId) -> TypeStorage {
        let Some((_, def)) = self.types.get(id.0 as usize) else {
            return TypeStorage::Undecided;
        };
        match def {
            HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } => TypeStorage::Object,
            HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. } => TypeStorage::Value,
            HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => TypeStorage::Undecided,
        }
    }
}

/// How the instances of a type are stored.
#[derive(Clone, Copy)]
enum TypeStorage {
    /// An object reached by reference, laid out after its bases' fields.
    Object,
    /// A value copied into its holder: no other type's name reaches it.
    Value,
    /// A trait or an alias: which storage it names depends on the value.
    Undecided,
}

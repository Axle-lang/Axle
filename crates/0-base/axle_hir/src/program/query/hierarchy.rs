//! Class-hierarchy walks on [`HirProgram`].
//!
//! The `base`-chain traversal every inheritance query builds on. Kept
//! beside the read-side accessors in [`super::queries`] (which owns the
//! single-step [`HirProgram::class_base`]) but split out so neither file
//! carries the other's bulk.

use axle_common::limits;

use axle_sema_kernel::graph::chain::{walk_chain, Chain};

use crate::ids::TypeId;
use crate::program::HirProgram;
use crate::HirTypeDef;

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
}

//! Class-hierarchy walks on [`HirProgram`].
//!
//! The `base`-chain traversal every inheritance query builds on. Kept
//! beside the read-side accessors in [`super::queries`] (which owns the
//! single-step [`HirProgram::class_base`]) but split out so neither file
//! carries the other's bulk.

use super::HirProgram;
use crate::ids::TypeId;

impl HirProgram {
    /// Walk `id`'s `base` chain, most-derived first. Yields `id`,
    /// then its immediate parent, then its grandparent, … Stops at
    /// the first non-class or at `MAX_INHERITANCE_DEPTH` (guard
    /// against a malformed cyclic chain).
    pub fn base_chain(&self, id: TypeId) -> impl Iterator<Item = TypeId> + '_ {
        let mut cur = Some(id);
        let mut depth = 0;
        std::iter::from_fn(move || {
            let next = cur?;
            if depth > axle_common::limits::MAX_INHERITANCE_DEPTH {
                cur = None;
                return None;
            }
            depth += 1;
            // `class_base` resolves the parent via a bounds-checked
            // lookup, so a stray / unregistered `TypeId` ends the
            // chain instead of panicking.
            cur = self.class_base(next);
            Some(next)
        })
    }
}

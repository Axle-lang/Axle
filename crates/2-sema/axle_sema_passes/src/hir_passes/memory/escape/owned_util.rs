//! Shared owned-graph classifiers for the escape passes.
//!
//! The question both the owned-child promotions ([`super::owned_stack`],
//! [`super::owned_arena`]) and the arena pass ([`super::arena`]) ask: what does
//! tearing a class down do. Kept apart from either pass so they read the same
//! facts and cannot drift.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::Finalization;

use axle_hir::program::HirProgram;

/// What tearing each class down *does*, for the tier decisions that ask.
///
/// # Why a map of verdicts and not the set of classes with a destructor
///
/// A tier decision needs three answers, because two of them are not the same
/// refusal. A user-written `drop()` may close a handle, so a bulk reclaim must
/// not take its storage. A **synthesised** field-release destructor runs no user
/// code: what it owes is the deallocation of what its fields point at, which is a
/// question about *those fields' tiers*, not about this class. A trivial class
/// owes nothing.
///
/// # What an absent entry means
///
/// [`Finalization::UserEffecting`], the same direction
/// [`ClassFacts`](axle_hir::program::ClassFacts) takes for every fact it carries. A type
/// with no facts slot — an `exception` is a distinct circuit and has none —
/// therefore forfeits the cheap tier rather than having an effect skipped when
/// its chunk is recycled. Built once per pass, so the per-allocation lookup stays
/// O(1).
///
/// # Why the destructor id rides along
///
/// A caller that promotes a non-trivial class needs the function to register,
/// and that is [`axle_hir_core::verdict::DtorOrigin::function`] — carried on the very
/// [`ClassFacts`](axle_hir::program::ClassFacts) this walk opens.
pub(super) struct ClassTeardowns {
    by_class: HashMap<TypeId, ClassTeardown>,
}

impl ClassTeardowns {
    /// Read the verdict every facts-carrying class of `program` holds.
    pub(super) fn of_program(program: &HirProgram) -> Self {
        let by_class = program
            .types
            .iter()
            .filter_map(|(tid, def)| {
                let facts = def.class_facts()?;
                Some((
                    *tid,
                    ClassTeardown {
                        finalization: facts.finalization,
                        dtor: facts.dtor.function(),
                    },
                ))
            })
            .collect();
        ClassTeardowns { by_class }
    }

    /// The recorded teardown of `class`, if the class carries facts.
    pub(super) fn get(&self, class: TypeId) -> Option<&ClassTeardown> {
        self.by_class.get(&class)
    }

    /// The verdict for `class`, conservative when nothing recorded one.
    pub(super) fn finalization_of(&self, class: TypeId) -> Finalization {
        self.get(class)
            .map_or(Finalization::UserEffecting, |teardown| {
                teardown.finalization
            })
    }

    /// The destructor of `class` when its whole teardown is the synthesised
    /// release of its own fields: the function a bulk reclaim stands in for.
    pub(super) fn field_release_destructor(&self, class: TypeId) -> Option<FunctionId> {
        self.get(class)
            .filter(|teardown| teardown.finalization == Finalization::FieldRelease)
            .and_then(|teardown| teardown.dtor)
    }
}

/// What one class's teardown is, and which function performs it.
#[derive(Clone, Copy)]
pub(super) struct ClassTeardown {
    /// What running the teardown does — see [`Finalization`].
    pub finalization: Finalization,
    /// The destructor to invoke, or hand to an allocator that will. `None`
    /// exactly when [`Self::finalization`] is [`Finalization::Trivial`], since
    /// both are derived from the same [`axle_hir_core::verdict::DtorOrigin`] by one pass.
    pub dtor: Option<FunctionId>,
}

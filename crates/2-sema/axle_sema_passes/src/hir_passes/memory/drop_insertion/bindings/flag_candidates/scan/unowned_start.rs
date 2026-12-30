//! The bindings that start on nothing this body releases and are given a value of its
//! own later.
//!
//! | The name starts | Its slot holds |
//! |---|---|
//! | on a borrowed parameter | the caller's object |
//! | with no value, as a struct or an enum | nothing yet, and no null to say so |
//!
//! ```text
//! var cur = p;                         // the caller's: the flag starts set
//! while (more) { cur = step(cur); }    // this body's: the store clears it
//! …                                    // exit: released unless no turn ran
//! ```
//!
//! Which of the two the name holds at the exit is known at run time only, which is
//! what a drop flag says. A store that runs on every path needs none: the name is
//! this body's from there on (`bindings::caller_owned_params`), and a name with no value
//! takes that store as its declaration (`stores::first_store`).
//!
//! Entry: the declarations and the stores, in visit order. Exit: the bindings that
//! were given a value this body releases by their name.

use std::collections::{BTreeSet, HashSet};

use axle_common::OwnershipKind;
use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::program::HirFunction;
use axle_hir::stmt::HirVariableDecl;

use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::ReclaimableTypes;

/// The bindings of one body that start on nothing it releases.
#[derive(Debug, Default)]
pub(in crate::hir_passes::memory::drop_insertion) struct UnownedStarts {
    /// The parameters whose value stays the caller's.
    borrowed: HashSet<ParamId>,
    /// The bindings declared from one of them, or with no value.
    declared: BTreeSet<LocalId>,
    /// The locals some store gives a value of this body's.
    given: BTreeSet<LocalId>,
}

impl UnownedStarts {
    /// The parameters of `f` a name may start on.
    pub(super) fn of(f: &HirFunction) -> Self {
        let borrowed = f
            .params
            .iter()
            .filter(|param| matches!(param.ownership, OwnershipKind::Borrowed))
            .map(|param| param.id)
            .filter(|param| f.receiver_param() != Some(*param));
        Self {
            borrowed: borrowed.collect(),
            ..Self::default()
        }
    }

    /// `decl` declares a name whose type `types` admits for a release.
    pub(super) fn note_declaration(&mut self, decl: &HirVariableDecl, types: ReclaimableTypes<'_>) {
        let starts_unowned = match &decl.init {
            Some(init) => {
                let source = init.peel_casts().reads_param();
                source.is_some_and(|param| self.borrowed.contains(&param))
            }
            None => types.is_inline_value(&decl.ty),
        };
        if starts_unowned {
            self.declared.insert(decl.local);
        }
    }

    /// Some store gives `target` a value this body releases by its name.
    pub(super) fn note_owned_store(&mut self, target: LocalId) {
        self.given.insert(target);
    }

    /// The bindings that start unowned and are given a value of this body's.
    pub(super) fn given_a_value(&self) -> impl Iterator<Item = LocalId> + '_ {
        self.declared.intersection(&self.given).copied()
    }

    pub(super) fn contains(&self, local: LocalId) -> bool {
        self.declared.contains(&local) && self.given.contains(&local)
    }
}

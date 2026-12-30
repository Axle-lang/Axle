//! The bindings that start on a value the caller lent and are given one of this
//! body's own later.
//!
//! ```text
//! var cur = p;                         // the caller's: the flag starts set
//! while (more) { cur = step(cur); }    // this body's: the store clears it
//! …                                    // exit: released unless no turn ran
//! ```
//!
//! Which of the two the name holds at the exit is known at run time only, which is
//! what a drop flag says. A store that runs on every path needs none: the name is
//! this body's from there on (`bindings::caller_owned_params`).
//!
//! Entry: the declarations and the stores, in visit order. Exit: the bindings that
//! were given a value this body releases by their name.

use std::collections::{BTreeSet, HashSet};

use axle_common::OwnershipKind;
use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::program::HirFunction;
use axle_hir::stmt::HirVariableDecl;

/// The bindings of one body that start on a value the caller lent.
#[derive(Debug, Default)]
pub(in crate::hir_passes::memory::drop_insertion) struct LentStarts {
    /// The parameters whose value stays the caller's.
    borrowed: HashSet<ParamId>,
    /// The bindings declared from one of them.
    declared: BTreeSet<LocalId>,
    /// The locals some store gives a value of this body's.
    given: BTreeSet<LocalId>,
}

impl LentStarts {
    /// What `f` may start a name on. Nothing in a machine, whose parameters live in
    /// a frame a cancel tears down.
    pub(super) fn of(f: &HirFunction) -> Self {
        if f.is_machine() {
            return Self::default();
        }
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

    pub(super) fn note_declaration(&mut self, decl: &HirVariableDecl) {
        let source = decl
            .init
            .as_ref()
            .and_then(|init| init.peel_casts().reads_param());
        if source.is_some_and(|param| self.borrowed.contains(&param)) {
            self.declared.insert(decl.local);
        }
    }

    /// Some store gives `target` a value this body releases by its name.
    pub(super) fn note_owned_store(&mut self, target: LocalId) {
        self.given.insert(target);
    }

    /// The bindings that start lent and are given a value of this body's.
    pub(super) fn given_a_value(&self) -> impl Iterator<Item = LocalId> + '_ {
        self.declared.intersection(&self.given).copied()
    }

    pub(super) fn contains(&self, local: LocalId) -> bool {
        self.declared.contains(&local) && self.given.contains(&local)
    }
}

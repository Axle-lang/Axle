//! What a declaration owes the drop flags: the flag of the value it binds is
//! minted, joined or refused right behind it.
//!
//! ```text
//! let a = new T();   let __moved$a = false;       // Mint
//! let b = a;                                      // Join: reads `__moved$a`
//! ```
//!
//! Entry: a declaration of a planned name, before and after it is handled.
//! Exit: the name reads a flag, or its release is withheld.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::stmt::{HirStmt, HirVariableDecl};

use super::drop_flags::FlagState;
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan};
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What the walk decides about a binding when it reaches the declaration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum FlagIntent {
    /// The pre-walk named no flag for the binding.
    NoFlag,
    /// A candidate that holds storage this body owns: file its release and mint
    /// the flag.
    Mint(LocalId),
    /// A name that copies the owner of a flagged value: it reaches the owner's
    /// backing, so it reads that value's flag and the move of either sets the
    /// one the release reads.
    Join(LocalId),
    /// A candidate whose value this body does not own, so nothing releases it
    /// here: it is withheld, as a name moved on every path is.
    Withhold(LocalId),
}

impl Walker<'_> {
    /// What the declaration `decl` owes the flags, asked before it is handled.
    ///
    /// Asked of the initialiser and the type rather than of the shape the
    /// pre-walk saw: the flagged release frees the value the name holds, so the
    /// value must be storage this body obtained and the type one a release
    /// frees. The binding of an `own` parameter holds storage the caller
    /// transferred (`bindings::own_param_binding`), which this body obtained
    /// as surely as an allocation.
    pub(in super::super) fn flag_intent(&self, decl: &HirVariableDecl) -> FlagIntent {
        let local = decl.local;
        if self.drop_flags.is_alias(local) {
            return FlagIntent::Join(local);
        }
        if !self.drop_flags.is_candidate(local) {
            return FlagIntent::NoFlag;
        }
        let fresh = self.adopted_params.contains(&local)
            || self.null_starts.contains(local)
            || self.drop_flags.starts_unowned(local)
            || decl
                .init
                .as_ref()
                .is_some_and(|init| self.stored_value_is_owned(init))
            || self.foreign_choice.is_some();
        let owns_storage = self.local_tys.get(&local).is_some_and(|ty| {
            ty.peel_nullable().is_dynamic_array()
                || self.owned_object_drop(ty).is_some()
                || self.tables.is_owning_value(ty)
        });
        match fresh && owns_storage {
            true => FlagIntent::Mint(local),
            false => FlagIntent::Withhold(local),
        }
    }

    /// Carry out `intent` once the declaration has been handled, pushing the flag
    /// declaration to `out` right behind it.
    pub(in super::super) fn settle_drop_flag(
        &mut self,
        intent: FlagIntent,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        match intent {
            FlagIntent::NoFlag => {}
            FlagIntent::Withhold(local) => self.withhold_moved(local),
            FlagIntent::Mint(local) => {
                self.mint_flag_or_withhold(local, span, out);
                self.start_flag_as_the_branch_left_it(local, span, out);
                self.enrol_if_flagged(local);
                self.settle_parting(local, span, out);
            }
            FlagIntent::Join(alias) => {
                self.join_flag_or_withhold(alias);
                self.enrol_if_flagged(alias);
                self.settle_parting(alias, span, out);
            }
        }
    }

    /// The declaration bound a choice of two owners: its flag starts as the
    /// branch that ran left it. A name that got no flag was withheld, and owes
    /// nothing on either branch.
    fn start_flag_as_the_branch_left_it(
        &mut self,
        local: LocalId,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        match self.flag_of(local) {
            Some(flag) => out.extend(self.flag_follows_the_branch(flag, span)),
            None => self.foreign_choice = None,
        }
    }

    /// Hold the walk to every door of `local` once its declaration gave it a
    /// flag: from here on, a door the walk does not reach is a release twice.
    fn enrol_if_flagged(&mut self, local: LocalId) {
        if self.flag_of(local).is_some() {
            self.drop_flags.door_marks_mut().enrol(local);
        }
    }

    /// The declaration put `alias` on its owner's backing, so it reads that
    /// value's flag. A value without one was withheld, and the alias names the
    /// same withheld value.
    fn join_flag_or_withhold(&mut self, alias: LocalId) {
        if self.flag_of(alias).is_none() {
            self.withhold_moved(alias);
        }
    }

    /// File the release of `local` under its own name, then declare its flag.
    ///
    /// The declaration did not file one when the allocation's escape verdict
    /// says it left the frame, and that is exactly the case a flag serves: the
    /// storage leaves on some paths only. A name that does not end up holding
    /// its own release — another name reached the storage first — cannot carry a
    /// guard that frees it, so it is withheld.
    fn mint_flag_or_withhold(&mut self, local: LocalId, span: Span, out: &mut Vec<HirStmt>) {
        self.file_release_acquired(local, ReleasePlan::ByType);
        if !self.releases.holds_release(&Backed::Local(local)) {
            self.withhold_moved(local);
            return;
        }
        let state = match self.drop_flags.starts_unowned(local) {
            true => FlagState::Set,
            false => FlagState::Clear,
        };
        if self.declare_flag_of(local, state, span, out).is_none() {
            self.withhold_moved(local);
        }
    }

    /// Mint a flag, in `state`, for the value `local` reaches now and push its
    /// declaration to `out`. `None`, with nothing declared, when `local`
    /// reaches no backing: the caller then withholds the release the flag
    /// would have guarded, or that release runs unguarded.
    #[must_use = "a release with no flag minted must be withheld"]
    pub(in super::super) fn declare_flag_of(
        &mut self,
        local: LocalId,
        state: FlagState,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> Option<LocalId> {
        let value = self.releases.backing_of(&Backed::Local(local))?;
        let flag = self.declare_flag(local, state, span, out);
        self.drop_flags.enrol(value, flag);
        Some(flag)
    }
}

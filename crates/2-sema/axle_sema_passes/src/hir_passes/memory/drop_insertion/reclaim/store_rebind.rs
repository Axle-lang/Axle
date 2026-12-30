//! A store `x = c` from another local moves the name `x` onto `c`'s backing,
//! and decides whether the release of that backing moves with it.
//!
//! The release stays with `c` unless `x` outlives `c`, both are filed and typed
//! alike, and every path to `x`'s exit either runs the store or leaves `x`
//! holding a value it owned alone: then it passes to `x`, because `c`'s block
//! ends first and a release left there frees a buffer `x` still reads. The
//! buffer `x` leaves is handed to a name that still reaches it, when one does,
//! unless that name is declared again on each turn of a loop `x` outlives.
//!
//! A run of stores that only trades values between owners is settled before the
//! first of them is read here ([`super::exchange`]).
//!
//! Entry: the store, with the ledger and the scope stack at its walk position.
//! Exit: the ledger files `x` on its new backing and the scope stack registers
//! the release where the ledger says it lives.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_sema_decisions::Blocker;
use axle_sema_ownership::ledger::{Claim, Repointed};

use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, LoanCause, Withheld};
use crate::hir_passes::memory::drop_insertion::position::StoreSite;
use crate::hir_passes::memory::drop_insertion::program::collectors::AssignedName;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What became of the buffer a store displaced, once the ledger moved the name.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum DisplacedBacking {
    /// A name that still reaches it inherited its release: the store must not
    /// release it as well.
    HandedOn,
    /// A name still reaches it and cannot release it: neither may the store.
    StillNamed,
    /// No name reaches it, or the name did not move: whatever releases it is
    /// the store.
    Abandoned,
}

/// Whether a store moves the release of the value it stores.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReleaseTransfer {
    /// The release passes to the name stored into.
    Passes,
    /// The source keeps the release, and the target is an alias of it.
    Stays,
}

/// What the ledger says about `target = src` before the name moves: the plan
/// `target` holds is the one it is about to leave.
#[derive(Clone, Copy, Debug)]
struct TransferEvidence {
    /// Filed and typed alike, `src` holding its own release, nothing withheld,
    /// and `target` declared in a block that encloses `src`'s.
    alike: bool,
    /// The store is a statement of `target`'s own block, so no path reaches
    /// `target`'s exit around it.
    on_every_path: bool,
    /// `target` held the release of the backing it leaves.
    target_held: bool,
    /// `src` is declared in the store's own block: each run of the block binds
    /// it to a value of its own.
    src_is_local_to_the_block: bool,
}

/// Who reaches the backing a store left, seen from the block the store sits in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LeftBacking {
    /// No name a later statement can read.
    Unreached,
    /// A name declared in the store's own block, ahead of the store: it goes out
    /// of scope on the paths that ran the store, and on no other.
    ReachedInsideOnly,
    /// A name some path that skips the store reads too, or none that was owed
    /// the release.
    ReachedOutside,
}

/// What became of the release a store passes to the name it stores into.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PassedRelease {
    /// The target holds it.
    Filed,
    /// The source had no release to pass.
    NothingToPass,
    /// The ledger refused the target's claim.
    Refused(Claim),
    /// The claim was granted and no block is known to owe the release.
    NoBlockToOweIt,
}

impl PassedRelease {
    /// `true` when the source gave up a release nothing else now runs. A held
    /// claim is not one: a release is already filed on the backing.
    fn leaves_unreleased(self) -> bool {
        match self {
            PassedRelease::Refused(Claim::Withheld(_) | Claim::Unproven(_))
            | PassedRelease::NoBlockToOweIt => true,
            PassedRelease::Refused(Claim::Held(_) | Claim::Granted(_))
            | PassedRelease::Filed
            | PassedRelease::NothingToPass => false,
        }
    }
}

impl TransferEvidence {
    /// The verdict, once the ledger has said what the store did to the backing
    /// `target` left.
    ///
    /// A store some path skips is safe to pass the release through only when
    /// `target` owned its old value alone: on the skipping path its exit then
    /// releases that value, which nobody else does. A name of the store's own
    /// block that inherits it is not there on that path either, as long as `src`
    /// is not: a `src` from outside would lose its release to `target` on a path
    /// that never stored it. A value a name outside still reaches is handed to
    /// that name on every path, so the skipping path would release it twice.
    fn verdict(self, left: LeftBacking) -> ReleaseTransfer {
        let only_run_paths_release_it = match left {
            LeftBacking::Unreached => true,
            LeftBacking::ReachedInsideOnly => self.src_is_local_to_the_block,
            LeftBacking::ReachedOutside => false,
        };
        let skipping_path_is_safe = self.target_held && only_run_paths_release_it;
        let reaches_every_exit = self.on_every_path || skipping_path_is_safe;
        match self.alike && reaches_every_exit {
            true => ReleaseTransfer::Passes,
            false => ReleaseTransfer::Stays,
        }
    }
}

impl Walker<'_> {
    /// Move the name a store rebinds onto the backing it now reaches, and say
    /// what became of the buffer it left.
    pub(in super::super) fn rebind_stored_name(
        &mut self,
        pair: AssignedName,
        site: StoreSite,
    ) -> DisplacedBacking {
        let (target, src) = (pair.target, pair.src);
        let strong = self
            .local_tys
            .get(&target)
            .is_some_and(HirType::is_strong_refcounted);
        if src == target || strong {
            return DisplacedBacking::Abandoned;
        }
        let by_hand = self
            .releases
            .withheld_reason_against(&Backed::Local(target))
            .copied();
        let owner = self.owner_in_this_block(src);
        let evidence = self.transfer_evidence(target, owner, site);
        let moved = self
            .releases
            .repoint(Backed::Local(target), Backed::Local(src));
        // A name that held nothing (`var o : T | null = null`) leaves nothing
        // behind, and reads the storage of another from here on all the same.
        if moved.left == moved.joined {
            self.lend_owners_outlived_by(target, [src]);
            return DisplacedBacking::Abandoned;
        }
        let transfer = evidence.verdict(self.left_backing(&moved, site));
        match transfer {
            ReleaseTransfer::Passes => {
                if self.pass_release_to(target, owner).leaves_unreleased() {
                    self.note_unreleased(
                        target,
                        Blocker::PassedReleaseRefused,
                        "is passed a release it cannot file",
                    );
                }
            }
            // The scope stack is a second structure: a name left on it is
            // emitted whatever the ledger decided. `target` is off both
            // backings' filings, so its entry would free storage this name no
            // longer holds (a no-op when it never did).
            ReleaseTransfer::Stays => self.drop_scope_entry(target),
        }
        self.lend_owners_outlived_by(target, [src]);
        let handoff = match moved.successor {
            Some(Backed::Local(next)) => self.hand_left_backing_to(next, pair, transfer),
            Some(_) | None => DisplacedBacking::Abandoned,
        };
        if let Some(reason) = by_hand {
            self.carry_withholding(target, reason);
        }
        handoff
    }

    /// Give the release of the backing `pair` left to `next`, which still
    /// reaches it.
    ///
    /// A name declared again on each turn of a loop the target outlives takes it
    /// only when the target left the store with a release of its own
    /// ([`ReleaseTransfer::Passes`]). Otherwise the target shares its new value
    /// with the name it was read from, `next` reads that shared value on the
    /// following turn, and its release would free storage still owed one.
    ///
    /// A name the turns of a loop may have left on either of two storages takes it
    /// in no case (`mixed_by_turns`).
    fn hand_left_backing_to(
        &mut self,
        next: LocalId,
        pair: AssignedName,
        transfer: ReleaseTransfer,
    ) -> DisplacedBacking {
        let redeclared_each_turn = match (
            self.decl_scope.get(&pair.target),
            self.decl_scope.get(&next),
        ) {
            (Some(outer), Some(inner)) => self.exits.repeats_within(*outer, *inner),
            (None, _) | (_, None) => false,
        };
        let shares_on_the_next_turn = redeclared_each_turn && transfer == ReleaseTransfer::Stays;
        if shares_on_the_next_turn || self.mixed_by_turns.contains(&next) {
            let cause = match shares_on_the_next_turn {
                true => LoanCause::SharedOnTheNextTurn,
                false => LoanCause::LeftOnEitherStorage,
            };
            self.lend_on_some_paths(next, cause);
            return DisplacedBacking::StillNamed;
        }
        match self.inherit_release(next) {
            true => {
                self.handed_on.insert(pair.at);
                DisplacedBacking::HandedOn
            }
            false => DisplacedBacking::Abandoned,
        }
    }

    /// `reader` holds from here on what `names` hold, which may be storage any name
    /// they were read from owns. An owner whose block ends before `reader`'s
    /// releases nothing, or `reader` would read what it freed.
    ///
    /// ```text
    ///   { let t = make();
    ///     let u = yes ? t : make();     u reaches t
    ///     o = u; }                      o reads u, so o reads t: t is lent
    /// ```
    pub(super) fn lend_owners_outlived_by(
        &mut self,
        reader: LocalId,
        names: impl IntoIterator<Item = LocalId>,
    ) {
        let reached = self.held_with(names.into_iter().collect());
        let mut ending_first: Vec<LocalId> = reached
            .into_iter()
            .filter(|name| self.holds_its_own_release(*name) && self.ends_before(*name, reader))
            .collect();
        ending_first.sort_unstable();
        for owner in ending_first {
            self.lend_on_some_paths(owner, LoanCause::OwnerEndsFirst);
        }
    }

    /// `true` when the release of what `name` holds is filed under `name`.
    fn holds_its_own_release(&self, name: LocalId) -> bool {
        self.releases.holder(&Backed::Local(name)) == Some(&Backed::Local(name))
    }

    /// `true` when `owner` is declared in a block strictly inside `reader`'s.
    fn ends_before(&self, owner: LocalId, reader: LocalId) -> bool {
        match (self.decl_scope.get(&reader), self.decl_scope.get(&owner)) {
            (Some(outer), Some(inner)) => outer != inner && self.exits.encloses(*outer, *inner),
            (None, _) | (_, None) => false,
        }
    }

    /// The storage `local` holds has another owner on some path or turn that no
    /// walk position tells apart: nobody releases it.
    pub(super) fn lend_on_some_paths(&mut self, local: LocalId, cause: LoanCause) {
        self.note_unreleased(local, cause.blocker(), cause.explain());
        let displaced = self
            .releases
            .withhold(Backed::Local(local), Withheld::LentOnSomePaths(cause));
        self.honour(displaced);
        self.drop_scope_entry(local);
    }

    /// Who reaches the backing `moved` left. A store nested in an expression may
    /// be skipped by a path that still runs the rest of its block.
    fn left_backing(&self, moved: &Repointed<Backed>, site: StoreSite) -> LeftBacking {
        if moved.abandoned.is_some() || self.only_ended_names_reach(moved) {
            return LeftBacking::Unreached;
        }
        let heir_scope = match (&moved.successor, site) {
            (Some(Backed::Local(next)), StoreSite::Statement) => self.decl_scope.get(next),
            (Some(_) | None, StoreSite::Nested) | (Some(_) | None, StoreSite::Statement) => None,
        };
        match heir_scope == Some(&self.current_scope()) {
            true => LeftBacking::ReachedInsideOnly,
            false => LeftBacking::ReachedOutside,
        }
    }

    /// `true` when every name that still reaches the backing `moved` left belongs to a
    /// block that has ended.
    ///
    /// ```text
    /// if (c) { let one = make(); t = one; }     t and `one` reach the same storage
    /// else   { let two = make(); t = two; }     `one` is over: nobody reads what t leaves
    /// ```
    fn only_ended_names_reach(&self, moved: &Repointed<Backed>) -> bool {
        let Some(heir) = &moved.successor else {
            return false;
        };
        let mut still_named = self.releases.names_reaching(heir).iter();
        still_named.all(|name| self.has_ended(name))
    }

    /// `true` when `name` is a local of a block that has closed.
    fn has_ended(&self, name: &Backed) -> bool {
        match name {
            Backed::Local(local) => {
                let scope = self.decl_scope.get(local);
                scope.is_some_and(|scope| !self.scope_is_open(*scope))
            }
            Backed::Param(_) | Backed::Field(_) => false,
        }
    }

    /// The name that releases what `src` holds, when the store's own block declares it:
    /// `{ let made = make(); let again = made; t = again; }` takes the release of `made`.
    /// `src` itself otherwise.
    fn owner_in_this_block(&self, src: LocalId) -> LocalId {
        let Some(Backed::Local(owner)) = self.releases.holder(&Backed::Local(src)) else {
            return src;
        };
        match self.decl_scope.get(owner) == Some(&self.current_scope()) {
            true => *owner,
            false => src,
        }
    }

    /// `true` when `target` releases what `src` holds the way `src` does: both have one
    /// type, or `target` is the nullable form of it, whose release skips a null.
    fn is_released_like(&self, target: LocalId, src: LocalId) -> bool {
        let (held, joined) = (self.local_tys.get(&target), self.local_tys.get(&src));
        held == joined || held.map(HirType::peel_nullable) == joined
    }

    /// What decides whether the release of `src`'s storage passes to `target`
    /// with the store, read before the name moves.
    ///
    /// Alike, because the release `target` emits at its scope exit is shaped by
    /// its own type and the plan of the backing it reaches; a different class or
    /// a different tier would free the value the wrong way. The walk visits a
    /// loop body or a branch once, so where the store sits says whether one
    /// static verdict holds on every path ([`TransferEvidence::verdict`]).
    fn transfer_evidence(
        &self,
        target: LocalId,
        src: LocalId,
        site: StoreSite,
    ) -> TransferEvidence {
        let (target_name, src_name) = (Backed::Local(target), Backed::Local(src));
        let plans = (
            self.releases.plan(&target_name),
            self.releases.plan(&src_name),
        );
        let same_plan = match plans {
            (Some(held), Some(joined)) => held == joined,
            (None, _) | (_, None) => false,
        };
        let src_holds = self.releases.holder(&src_name) == Some(&src_name);
        let withheld =
            self.releases.is_withheld(&target_name) || self.releases.is_withheld(&src_name);
        let target_scope = self.decl_scope.get(&target).copied();
        let outlives = match (target_scope, self.decl_scope.get(&src)) {
            (Some(outer), Some(inner)) => self.exits.encloses(outer, *inner),
            (None, _) | (_, None) => false,
        };
        let on_every_path = match site {
            StoreSite::Statement => target_scope == Some(self.current_scope()),
            StoreSite::Nested => false,
        };
        TransferEvidence {
            alike: same_plan
                && self.is_released_like(target, src)
                && src_holds
                && !withheld
                && outlives,
            on_every_path,
            target_held: self.releases.holder(&target_name) == Some(&target_name),
            src_is_local_to_the_block: self.decl_scope.get(&src) == Some(&self.current_scope()),
        }
    }

    /// `target` now holds the release of the backing it joined: `src`'s filing
    /// and scope entry are retired, and `target` files and registers its own in
    /// the block it was declared in.
    ///
    /// `src`'s filing is retracted whether or not it held one: the plan read
    /// first is what says there is a release to pass on.
    fn pass_release_to(&mut self, target: LocalId, src: LocalId) -> PassedRelease {
        let (target_name, src_name) = (Backed::Local(target), Backed::Local(src));
        let plan = self.releases.plan(&src_name).cloned();
        self.releases.withdraw(&src_name);
        self.drop_scope_entry(src);
        let Some(plan) = plan else {
            return PassedRelease::NothingToPass;
        };
        let claim = self.releases.claim(target_name, plan);
        if !claim.is_granted() {
            return PassedRelease::Refused(claim);
        }
        let owes_entry = self
            .exits
            .entries()
            .any(|entry| entry.released_local() == Some(target));
        let Some(serial) = self.decl_scope.get(&target).copied() else {
            return match owes_entry {
                true => PassedRelease::Filed,
                false => PassedRelease::NoBlockToOweIt,
            };
        };
        if !owes_entry {
            self.register_cleanup_in(target, serial);
        }
        PassedRelease::Filed
    }
}

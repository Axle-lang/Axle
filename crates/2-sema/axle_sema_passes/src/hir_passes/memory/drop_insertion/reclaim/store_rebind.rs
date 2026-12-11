//! A store `x = c` from another local moves the name `x` onto `c`'s backing,
//! and decides whether the release of that backing moves with it.
//!
//! The release stays with `c` unless `x` outlives `c`, both are filed and typed
//! alike, and every path to `x`'s exit either runs the store or leaves `x`
//! holding a value it owned alone: then it passes to `x`, because `c`'s block
//! ends first and a release left there frees a buffer `x` still reads. The
//! buffer `x` leaves is handed to a name that still reaches it, when one does.
//!
//! Entry: the store, with the ledger and the scope stack at its walk position.
//! Exit: the ledger files `x` on its new backing and the scope stack registers
//! the release where the ledger says it lives.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_sema_ownership::ledger::Repointed;

use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::program::collectors::AssignedName;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What became of the buffer a store displaced, once the ledger moved the name.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum DisplacedBacking {
    /// A name that still reaches it inherited its release: the store must not
    /// release it as well.
    HandedOn,
    /// No name reaches it, or the name did not move: whatever releases it is
    /// the store.
    Abandoned,
}

/// Where a store sits, which decides whether it runs whenever its target's
/// block runs past it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum StoreSite {
    /// A statement, or a block's tail: it runs each time control reaches it.
    Statement,
    /// Inside a larger expression, possibly under one arm of it.
    Nested,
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
}

impl TransferEvidence {
    /// The verdict, once the ledger has said what the store did to the backing
    /// `target` left.
    ///
    /// A store some path skips is safe to pass the release through only when
    /// `target` owned its old value alone: on the skipping path its exit then
    /// releases that value, which nobody else does. A value another name still
    /// reaches is handed to that name on every path, so the skipping path
    /// would release it twice.
    fn verdict(self, moved: &Repointed<Backed>) -> ReleaseTransfer {
        let skipping_path_is_safe = self.target_held && moved.abandoned.is_some();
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
        let evidence = self.transfer_evidence(target, src, site);
        let moved = self
            .releases
            .repoint(Backed::Local(target), Backed::Local(src));
        if moved.left == moved.joined {
            return DisplacedBacking::Abandoned;
        }
        match evidence.verdict(&moved) {
            ReleaseTransfer::Passes => self.pass_release_to(target, src),
            // The scope stack is a second structure: a name left on it is
            // emitted whatever the ledger decided. `target` is off both
            // backings' filings, so its entry would free storage this name no
            // longer holds (a no-op when it never did).
            ReleaseTransfer::Stays => self.drop_scope_entry(target),
        }
        let inherited = match moved.successor {
            Some(Backed::Local(next)) => self.inherit_release(next),
            Some(_) | None => false,
        };
        // A buffer the store leaves behind with a releaser of its own is not
        // the reclaim's to free as well.
        let handoff = match inherited {
            true => {
                self.handed_on.insert(pair.at);
                DisplacedBacking::HandedOn
            }
            false => DisplacedBacking::Abandoned,
        };
        if let Some(reason) = by_hand {
            self.carry_withholding(target, reason);
        }
        handoff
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
        let same_type = self.local_tys.get(&target) == self.local_tys.get(&src);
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
            alike: same_plan && same_type && src_holds && !withheld && outlives,
            on_every_path,
            target_held: self.releases.holder(&target_name) == Some(&target_name),
        }
    }

    /// `target` now holds the release of the backing it joined: `src`'s filing
    /// and scope entry are retired, and `target` files and registers its own in
    /// the block it was declared in.
    ///
    /// `src`'s filing is retracted whether or not it held one: the plan read
    /// first is what says there is a release to pass on.
    fn pass_release_to(&mut self, target: LocalId, src: LocalId) {
        let (target_name, src_name) = (Backed::Local(target), Backed::Local(src));
        let plan = self.releases.plan(&src_name).cloned();
        self.releases.withdraw(&src_name);
        self.drop_scope_entry(src);
        let Some(plan) = plan else {
            return;
        };
        if !self.releases.claim(target_name, plan).is_granted() {
            return;
        }
        let owes_entry = self
            .exits
            .entries()
            .any(|entry| entry.released_local() == Some(target));
        let Some(serial) = self.decl_scope.get(&target).copied() else {
            return;
        };
        if !owes_entry {
            self.register_cleanup_in(target, serial);
        }
    }
}

//! What this pass decided about each displaced value, on the kernel's registry.
//!
//! # What a resource is here
//!
//! Not the field. A field is a *place* that outlives every value it holds; the
//! storage this pass decides about is the one a store **displaces**, and there
//! is a different one per store. So the resource is keyed by the store site,
//! and a store is what
//! [`ReleaseLedger::rebind`](axle_sema_kernel::ownership::ReleaseLedger::rebind)
//! describes — the place goes on to name fresh storage, the old allocation is
//! abandoned, and abandoning it is what makes it this pass's business.
//!
//! # What it buys, and what it does not
//!
//! *Buys.* Every outcome is recorded, refusals included: a decline is a
//! [`Decline`] carrying its reason rather than a `return None` that reads like
//! "nothing to do here". And the two emission paths — the general walk and
//! `ctor_restores` — file against one registry per function, so if their mutual
//! exclusion ever broke, the second filing would come back [`Claim::Held`]
//! instead of becoming a second free.
//!
//! *Does not.* The ceiling against `drop_insertion`, the other producer that
//! releases storage reached through a field. That one releases a field's
//! **final** value where this releases its **superseded** ones; the two are
//! disjoint, and that disjointness is prose in two module docs rather than a
//! fact one registry holds. Making it a fact needs the registry to survive
//! between two passes and both to share a key space
//! (`.claude/roadmap/refactor.md` §40). Speaking the registry's vocabulary here
//! is what turns that from a rewrite into a wiring change.

use axle_hir::{HirLValue, HirNodeId};

use axle_hir_facts::place::receiver::{lvalue_field_key, PlaceRoot};
use axle_sema_kernel::ownership::{Claim, Origin, ReleaseLedger};

/// The storage a field store displaces, as the registry names it.
///
/// A field is a **place** that outlives every value it holds, so a place key
/// alone would call two successive values one storage. The generation comes
/// from the mechanism instead: [`Accounting::record`] rebinds the place after
/// each verdict, so the next store addresses a fresh backing. Putting the
/// store's own id in the key would get the same distinction and lose what the
/// place key buys — two spellings of one place resolving to one storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Displaced {
    /// A field of a receiver with a shallow root, keyed the way
    /// `drop_insertion` keys the same storage.
    Place(PlaceRoot, u32),
    /// A field whose receiver has no shallow root (`a.b.f`). Nothing can be
    /// matched against it — no other spelling resolves here — so it is keyed
    /// by the store, one resource each, and never aliases.
    Site(HirNodeId),
}

impl Displaced {
    /// The resource a store into `target` displaces.
    pub(super) fn of(target: &HirLValue, site: HirNodeId) -> Self {
        match lvalue_field_key(target) {
            Some((root, index)) => Displaced::Place(root, index),
            None => Displaced::Site(site),
        }
    }

    /// Whether the next store through this place addresses fresh storage.
    /// Only a place key can: a site key names one store and never recurs.
    fn is_place(self) -> bool {
        matches!(self, Displaced::Place(..))
    }
}

/// Why no reclaim is filed for a displaced value.
///
/// Every arm leaks the value on purpose, and says which purpose. That is the
/// direction this pass runs in throughout — an unproven fact declines rather
/// than frees — so the reasons are its actual contract, and naming them is what
/// separates a decision from an oversight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Decline {
    /// Whole-program eligibility refused the field: aliased-out somewhere, a
    /// store that does not move in a unique fresh owner, a base/derived view,
    /// or a refcounted slot whose balance is `refcount_balance`'s.
    NotEligible,
    /// Re-reading the receiver is not free of effect, so the reclaim cannot
    /// address the same object the store does without evaluating it twice.
    ImpureReceiver,
    /// The stored value reads the field the reclaim would free, and the reclaim
    /// runs first — freeing it would hand that read a dead block.
    ValueReadsField,
    /// Nothing is displaced: before a field's first store the slot holds
    /// whatever `zero_init` left, which is not a value to release.
    FirstStore,
    /// Not this pass's generation. The value a store **places** is released by
    /// the container's teardown — `drop_insertion`'s, not this one's — and
    /// saying so is what makes the two producers' split a fact the registry
    /// holds rather than a sentence in two module docs.
    HeldByTeardown,
}

/// What this pass decided for one store — and the reason, when it decided not
/// to.
///
/// A named verdict rather than `Option<HirStmt>` so a path reaching no
/// conclusion does not compile. `None` reads as "nothing to do", which is what
/// a forgotten case also reads as; the difference between the two is the whole
/// subject.
pub(super) enum Verdict {
    /// File this cleanup ahead of the store.
    ///
    /// Boxed because a `HirStmt` is large and the sibling arm is one discarded
    /// enum: unboxed, every verdict — including the far commoner refusal —
    /// would be sized for the statement.
    Reclaim(Box<axle_hir::HirStmt>),
    /// Leave the displaced value alone, for this reason.
    Declined(Decline),
}

/// One function's record of what became of every generation of every field.
///
/// # The model
///
/// A field place holds a **sequence** of values. A store ends one generation
/// and begins the next, and this pass decides the fate of the one it ends:
/// reclaimed here, or declined with a reason. The generation a store *begins*
/// is not this pass's to decide — it is either what the next store ends, or,
/// for the last store on that place, the field's final value, which the
/// container's teardown releases.
///
/// So [`Self::record`] files a verdict against the place's current backing and
/// then [`rebind`]s it, and [`Self::finish`] hands whatever is still open to
/// the teardown. After that, [`Self::unaccounted`] means one thing only: a
/// generation nobody decided about **and** nobody handed over — a clause this
/// pass is missing.
///
/// [`rebind`]: axle_sema_kernel::ownership::Resource::rebind
pub(super) struct Accounting {
    ledger: ReleaseLedger<Displaced, (), Decline>,
}

impl Accounting {
    pub(super) fn new() -> Self {
        Accounting {
            ledger: ReleaseLedger::new(),
        }
    }

    /// File `verdict` against the generation this store ends, and move the
    /// place on to the one it begins.
    pub(super) fn record(&mut self, r: Displaced, verdict: &Verdict) -> Claim {
        // The displaced value is the container's: eligibility proved every
        // store moved a unique fresh owner into the slot, so the generation a
        // store ends was placed by this program and is the container's to
        // release.
        self.ledger.originate(r, Origin::Held);
        let claim = match verdict {
            Verdict::Reclaim(_) => self.ledger.resource(r).claim(()),
            Verdict::Declined(why) => {
                let backing = self.ledger.resource(r).withhold(*why).backing;
                Claim::Withheld(backing)
            }
        };
        if r.is_place() {
            self.ledger.resource(r).rebind();
        }
        claim
    }

    /// Close the walk: every generation still open is a field's final value,
    /// and a field's final value is what the container's teardown releases.
    ///
    /// It cannot be said at the store — a generation is only *final* if no
    /// later store displaces it, and saying so early closes the backing that
    /// next store must claim. That was measured, not supposed: filing the
    /// hand-off at the store made the second reclaim come back `Withheld`, its
    /// cleanup was dropped, and the displaced buffer leaked once per
    /// construction.
    pub(super) fn finish(&mut self) {
        self.ledger.withhold_unaccounted(Decline::HeldByTeardown);
    }

    /// Generations nobody decided about and nobody handed over. Zero after
    /// [`Self::finish`], by construction — every store takes a [`Verdict`],
    /// which has no third arm — and checked as the guard on that construction
    /// rather than trusted.
    pub(super) fn unaccounted(&self) -> usize {
        self.ledger.unaccounted().count()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirStmt, HirStmtKind};

    use super::*;

    /// A store whose receiver has a shallow root: successive stores through it
    /// are successive generations of one place.
    fn place(field: u32) -> Displaced {
        Displaced::Place(PlaceRoot::SelfRecv, field)
    }

    /// A store whose receiver has none (`a.b.f`): one generation, keyed by the
    /// store, never rebound.
    fn site(n: u32) -> Displaced {
        Displaced::Site(HirNodeId::new(n))
    }

    fn reclaim() -> Verdict {
        Verdict::Reclaim(Box::new(HirStmt::new(HirStmtKind::Break, Span::dummy())))
    }

    // ── the verdict: every store gets one ────────────────────────────────

    #[test]
    fn test_accounting_every_verdict_leaves_nothing_unaccounted() {
        let mut a = Accounting::new();
        a.record(place(0), &reclaim());
        a.record(place(1), &Verdict::Declined(Decline::NotEligible));
        a.record(site(2), &Verdict::Declined(Decline::ValueReadsField));
        a.finish();
        assert_eq!(a.unaccounted(), 0);
    }

    /// The half that keeps the guard above honest: a store merely *seen* is
    /// unaccounted. Without it a counter that always answered zero would pass.
    #[test]
    fn test_accounting_a_seen_store_with_no_verdict_is_unaccounted() {
        let mut a = Accounting::new();
        a.ledger.declare(site(1));
        assert_eq!(a.unaccounted(), 1);
    }

    // ── the generations: what a rebind buys ──────────────────────────────

    /// Two stores through one place end two different values, so both filings
    /// are granted — the rebind between them is what says so. Without it the
    /// second is refused as an alias of the first, its reclaim is dropped, and
    /// the displaced buffer leaks once per construction.
    #[test]
    fn test_accounting_two_stores_through_one_place_are_two_generations() {
        let mut a = Accounting::new();
        assert!(a.record(place(3), &reclaim()).is_granted());
        assert!(a.record(place(3), &reclaim()).is_granted());
    }

    /// And the other half: a rootless receiver is never rebound, so a second
    /// filing on that one store is still refused. A rebind applied to every key
    /// would pass the test above while making the ceiling unreachable.
    #[test]
    fn test_accounting_a_rootless_receiver_has_one_generation() {
        let mut a = Accounting::new();
        assert!(a.record(site(9), &reclaim()).is_granted());
        assert!(matches!(a.record(site(9), &reclaim()), Claim::Held(_)));
    }

    // ── the ceiling: one generation, one release ─────────────────────────

    /// The two emission paths are mutually exclusive today; were that to stop
    /// being true, the second filing on one generation is refused rather than
    /// emitted twice.
    #[test]
    fn test_accounting_a_second_filing_on_one_generation_is_refused() {
        let mut a = Accounting::new();
        assert!(a.record(site(4), &reclaim()).is_granted());
        assert!(matches!(a.record(site(4), &reclaim()), Claim::Held(_)));
    }

    /// A decline is a decision, so it closes the generation: a later filing is
    /// told the storage is spoken for rather than granted.
    #[test]
    fn test_accounting_a_decline_refuses_a_later_filing() {
        let mut a = Accounting::new();
        a.record(site(5), &Verdict::Declined(Decline::ImpureReceiver));
        assert!(matches!(a.record(site(5), &reclaim()), Claim::Withheld(_)));
    }

    // ── the hand-off: the last generation is the teardown's ──────────────

    /// A store's own generation stays open until the walk ends, because only
    /// then is it known that no later store displaces it.
    #[test]
    fn test_accounting_the_final_generation_is_handed_over_at_the_end() {
        let mut a = Accounting::new();
        a.record(place(1), &reclaim());
        assert_eq!(a.unaccounted(), 1, "still a candidate for a later store");
        a.finish();
        assert_eq!(a.unaccounted(), 0, "and at the end it is the teardown's");
    }

    /// Why the hand-off waits: closing it at the store closes the backing the
    /// next store must claim. Filing it early made the second reclaim come back
    /// `Withheld`, its cleanup was dropped, and the buffer leaked once per
    /// construction — measured, not supposed.
    #[test]
    fn test_accounting_a_later_store_still_claims_what_an_earlier_one_placed() {
        let mut a = Accounting::new();
        assert!(a.record(place(2), &reclaim()).is_granted());
        assert!(a.record(place(2), &reclaim()).is_granted());
    }

    /// And `finish` revokes nothing: a granted reclaim survives the close, or
    /// every release this walk filed would be quietly un-filed.
    #[test]
    fn test_accounting_finish_leaves_a_granted_reclaim_alone() {
        let mut a = Accounting::new();
        a.record(site(7), &reclaim());
        a.finish();
        assert!(matches!(a.record(site(7), &reclaim()), Claim::Held(_)));
    }
}

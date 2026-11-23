//! Closing a walk — what it left open, in the caller's own names.
//!
//! [`ReleaseLedger::unaccounted`] answers "which storage has nobody decided
//! about" as bare ids, and a consumer reading that still has to say *which*
//! storage it means before the answer is a sentence anyone can act on.
//! [`Closed`] is that answer in the shape a caller disposes of:
//! [`ReleaseLedger::close`] consumes the ledger and hands back the readings,
//! each backing named by the first name interned for it.
//!
//! # Why closing is a call, and not a `Drop`
//!
//! The **ceiling** of the exactly-once discipline is a property of every single
//! operation — [`ReleaseLedger::claim`] refuses a second filing however the
//! writers are ordered — so it needs no closing step at all.
//!
//! The **floor** is its opposite: it is a property of the *walk*, and a walk
//! that ends without asking looks exactly like a walk that found nothing to
//! release. That asymmetry is what [`Closed`] removes: it is a value,
//! `#[must_use]`, and the workspace denies `unused_must_use`, so a caller that
//! closes and drops the answer does not compile.

use std::hash::Hash;

use super::ledger::{Origin, ReleaseLedger};

/// What a walk left open when it ended, in the caller's names.
///
/// Takes `self` from [`ReleaseLedger::close`] because the answer is the walk's
/// last word: a caller cannot close and keep filing, so a report and the ledger
/// it came from cannot come to disagree.
#[must_use = "a walk's residue is the floor's answer: `acquired()` names storage this body obtained and nobody released"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed<K> {
    acquired: Vec<K>,
    unproven: Vec<K>,
}

impl<K> Closed<K> {
    /// A reading assembled by a consumer that closed its own table rather than
    /// a [`ReleaseLedger`].
    pub(crate) fn from_parts(acquired: Vec<K>, unproven: Vec<K>) -> Self {
        Closed { acquired, unproven }
    }

    /// Storage this body **acquired** and no producer released — the leak by
    /// omission, and the set a consumer should find empty.
    ///
    /// A shape whose release happens *elsewhere* but was never filed lands here
    /// too — storage a `rebind` abandons, the value a call hands back, an `own`
    /// parameter a body returns — so it reads as the decisions a producer still
    /// owes rather than as defects alone.
    pub fn acquired(&self) -> &[K] {
        &self.acquired
    }

    /// Storage nobody vouched for, so every claim on it came back
    /// [`crate::ownership::Claim::Unproven`]. Not a defect of the ledger's:
    /// the fact that would let it through is one no producer supplied, which
    /// is what a consumer reads when it asks why some storage is not released.
    pub fn unproven(&self) -> &[K] {
        &self.unproven
    }

    /// `true` when neither reading found anything.
    pub fn is_empty(&self) -> bool {
        self.acquired.is_empty() && self.unproven.is_empty()
    }
}

impl<K: Eq + Hash + Clone, P, R> ReleaseLedger<K, P, R> {
    /// Close the ledger: consume it, and hand back the storage no producer
    /// decided about, each backing named by the first name interned for it.
    ///
    /// Two kinds of backing are deliberately not reported. One reached only
    /// through a container ([`Origin::Held`]) with nothing filed is the
    /// container's to release, which is what that origin says. One no name
    /// reaches has no name to hand back, and a release nothing names is a
    /// release nothing emits — the ledger reports that shape as an abandoned
    /// filing, not as the floor.
    pub fn close(self) -> Closed<K> {
        let mut acquired = Vec::new();
        let mut unproven = Vec::new();
        for id in self.unaccounted() {
            let Some(name) = self.backings.members(id).first().cloned() else {
                continue;
            };
            match self.origins.get(&id.index()) {
                Some(Origin::Acquired) => acquired.push(name),
                Some(Origin::Held) => {}
                None => unproven.push(name),
            }
        }
        Closed { acquired, unproven }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ownership::Claim;

    type Ledger = ReleaseLedger<&'static str, (), &'static str>;

    #[test]
    fn test_close_reports_an_acquired_backing_nobody_released() {
        let mut l = Ledger::new();
        l.originate("a", Origin::Acquired);
        let closed = l.close();
        assert_eq!(closed.acquired(), &["a"]);
        assert!(closed.unproven().is_empty());
        assert!(!closed.is_empty());
    }

    #[test]
    fn test_close_reports_nothing_once_the_release_is_filed() {
        let mut l = Ledger::new();
        l.originate("a", Origin::Acquired);
        let claim = l.claim("a", ());
        assert!(
            claim.is_granted(),
            "an acquired backing's first claim is granted"
        );
        assert!(l.close().is_empty());
    }

    #[test]
    fn test_close_reports_a_backing_nobody_vouched_for_as_unproven() {
        let mut l = Ledger::new();
        l.declare("a");
        let claim = l.claim("a", ());
        assert!(
            matches!(claim, Claim::Unproven(_)),
            "a claim with no origin behind it is refused"
        );
        let closed = l.close();
        assert!(closed.acquired().is_empty());
        assert_eq!(closed.unproven(), &["a"]);
    }

    #[test]
    fn test_close_does_not_report_storage_released_outside_the_ledger() {
        let mut l = Ledger::new();
        l.originate("a", Origin::Acquired);
        let displaced = l.withhold("a", "released by hand");
        assert!(
            displaced.superseded.is_none(),
            "nothing was filed to displace"
        );
        assert!(l.close().is_empty());
    }

    #[test]
    fn test_close_does_not_report_storage_a_container_owns() {
        let mut l = Ledger::new();
        l.originate("f", Origin::Held);
        assert!(
            l.close().is_empty(),
            "a Held backing is the container's to release"
        );
    }

    #[test]
    fn test_close_reports_the_first_name_a_backing_was_interned_under() {
        let mut l = Ledger::new();
        l.originate("first", Origin::Acquired);
        let merged = l.alias("second", "first");
        assert!(merged.superseded.is_none());
        let closed = l.close();
        assert_eq!(closed.acquired(), &["first"]);
    }

    #[test]
    fn test_close_of_an_empty_ledger_reports_nothing() {
        let closed = Ledger::new().close();
        assert!(closed.is_empty());
        assert!(closed.acquired().is_empty());
        assert!(closed.unproven().is_empty());
    }

    #[test]
    fn test_close_reports_acquired_storage_whose_only_filing_was_withdrawn() {
        let mut l = Ledger::new();
        l.originate("a", Origin::Acquired);
        let _ = l.claim("a", ());
        assert!(l.withdraw(&"a"), "the filing was there to retract");
        let closed = l.close();
        assert_eq!(
            closed.acquired(),
            &["a"],
            "a retraction hands the release back to the floor"
        );
    }

    #[test]
    fn test_close_names_an_abandoned_buffer_by_the_alias_still_reaching_it() {
        let mut l = Ledger::new();
        l.originate("self.buf", Origin::Acquired);
        assert_eq!(l.alias("old", "self.buf").superseded, None);
        l.rebind("self.buf");
        let closed = l.close();
        assert_eq!(
            closed.acquired(),
            &["old"],
            "the abandoned buffer's release is the alias's to make"
        );
        assert_eq!(
            closed.unproven(),
            &["self.buf"],
            "the fresh field storage has no origin yet"
        );
    }

    #[test]
    fn test_close_reports_one_acquired_storage_once_however_many_names_reach_it() {
        let mut l = Ledger::new();
        l.originate("a", Origin::Acquired);
        let _ = l.alias("b", "a");
        let _ = l.alias("c", "a");
        let closed = l.close();
        assert_eq!(closed.acquired(), &["a"]);
    }

    #[test]
    fn test_close_reports_one_unvouched_storage_once_however_many_names_reach_it() {
        let mut l = Ledger::new();
        l.declare("a");
        let _ = l.alias("b", "a");
        let closed = l.close();
        assert_eq!(closed.unproven(), &["a"]);
        assert!(closed.acquired().is_empty());
    }
}

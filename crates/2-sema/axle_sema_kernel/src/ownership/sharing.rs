//! Sharing — which families of objects may be held by more than one owning
//! place, and so must be counted rather than released by one owner.
//!
//! # Role in the pipeline
//!
//! [`ReleaseLedger`](super::ReleaseLedger) bounds the releases of one backing at
//! one; it cannot say that a *slot* receiving an object other places already
//! hold will release it a second time, because a slot's pointer is a run-time
//! value no name reaches. This module answers that question one level up, per
//! **family** — the set of kinds whose instances share one representation, so
//! one answer must serve them all (a class and its descendants, the
//! implementers of one dynamic slot type).
//!
//! A producer files what it saw:
//!
//! * [`SharingLedger::store`] — a value entered an owning place. A fresh or
//!   moved value has one holder and changes nothing; a value read out of another
//!   owning place has two, and the family needs counting.
//! * [`SharingLedger::unite`] — two families are one representation.
//! * [`SharingLedger::forbid`] — the family cannot be represented counted.
//!
//! [`SharingLedger::close`] consumes the ledger and answers each family's
//! [`Arity`].
//!
//! # Invariants
//!
//! * **Monotone**: a family goes `Sole → Counted` and never back; nothing filed
//!   later lowers an arity.
//! * **Order independent**: the arity and the witness set of a family are a
//!   function of the facts filed, not of the order they were filed in.
//! * **Deterministic**: families are listed in first-declared order and
//!   witnesses are sorted, so a report built from the answer is byte-stable.
//! * **Conservative towards counting**: nothing here ever *removes* a reason to
//!   count. A consumer that cannot prove a store unique files it as a
//!   [`Source::Place`], and the cost of being wrong is a count, never a double
//!   release.
//!
//! Language-agnostic (L0, R-09): the family, the place and the witness are the
//! caller's own types.

use std::collections::HashMap;
use std::hash::Hash;
use std::mem;

/// How the value entering an owning place is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source<P> {
    /// An object made right here, or the null a slot already holds: its only
    /// holder is the place receiving it.
    Fresh,
    /// An object another binding handed over and no longer holds.
    Moved,
    /// An object read out of the owning place `P`, which keeps holding it.
    Place(P),
}

/// What a family must do to be released exactly once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Arity {
    /// Every instance has one holder; its release is that holder's.
    #[default]
    Sole,
    /// Some instance may have several holders; the last release must free it.
    Counted,
    /// The family needs counting and a [`SharingLedger::forbid`] says its
    /// representation cannot carry a count.
    Unrepresentable,
}

/// Facts filed while a program is walked.
#[derive(Debug, Clone)]
pub struct SharingLedger<F, W> {
    index: HashMap<F, usize>,
    families: Vec<F>,
    parent: Vec<usize>,
    needs_count: Vec<Vec<W>>,
    forbids_count: Vec<Vec<W>>,
}

impl<F, W> Default for SharingLedger<F, W> {
    fn default() -> Self {
        Self {
            index: HashMap::new(),
            families: Vec::new(),
            parent: Vec::new(),
            needs_count: Vec::new(),
            forbids_count: Vec::new(),
        }
    }
}

impl<F: Eq + Hash + Clone, W: Ord + Clone> SharingLedger<F, W> {
    /// An empty ledger.
    pub fn new() -> Self {
        Self::default()
    }

    /// Make `family` known, so it is listed even if nothing else is filed
    /// against it.
    pub fn declare(&mut self, family: F) {
        self.slot(&family);
    }

    /// A value entered the owning place `into`, as a member of `family`.
    ///
    /// [`Source::Place`] of the same place is a self-assignment: no second
    /// holder appears.
    pub fn store<P: PartialEq>(&mut self, into: &P, family: F, source: Source<P>, witness: W) {
        match source {
            Source::Fresh | Source::Moved => self.declare(family),
            Source::Place(from) if from == *into => self.declare(family),
            Source::Place(_) => self.require_count(family, witness),
        }
    }

    /// `family` has an instance with several holders, whatever the cause.
    pub fn require_count(&mut self, family: F, witness: W) {
        let at = self.slot(&family);
        let root = self.root(at);
        self.needs_count[root].push(witness);
    }

    /// `family`'s representation cannot carry a count.
    pub fn forbid(&mut self, family: F, witness: W) {
        let at = self.slot(&family);
        let root = self.root(at);
        self.forbids_count[root].push(witness);
    }

    /// `a` and `b` share one representation: they are counted, or not, together.
    pub fn unite(&mut self, a: F, b: F) {
        let first = self.slot(&a);
        let second = self.slot(&b);
        let (first, second) = (self.root(first), self.root(second));
        if first == second {
            return;
        }
        let (kept, absorbed) = (first.min(second), first.max(second));
        self.parent[absorbed] = kept;
        let needs = mem::take(&mut self.needs_count[absorbed]);
        self.needs_count[kept].extend(needs);
        let forbids = mem::take(&mut self.forbids_count[absorbed]);
        self.forbids_count[kept].extend(forbids);
    }

    /// Consume the ledger and answer every family.
    #[must_use = "the verdict is the whole point of filing"]
    pub fn close(mut self) -> Sharing<F, W> {
        let mut verdicts = Vec::with_capacity(self.families.len());
        for at in 0..self.families.len() {
            let root = self.root(at);
            let mut needs = self.needs_count[root].clone();
            let mut forbids = self.forbids_count[root].clone();
            needs.sort();
            needs.dedup();
            forbids.sort();
            forbids.dedup();
            let arity = match (needs.is_empty(), forbids.is_empty()) {
                (true, _) => Arity::Sole,
                (false, true) => Arity::Counted,
                (false, false) => Arity::Unrepresentable,
            };
            verdicts.push(Verdict {
                arity,
                needs,
                forbids,
            });
        }
        Sharing {
            index: self.index,
            families: self.families,
            verdicts,
        }
    }

    fn slot(&mut self, family: &F) -> usize {
        if let Some(&at) = self.index.get(family) {
            return at;
        }
        let at = self.families.len();
        self.index.insert(family.clone(), at);
        self.families.push(family.clone());
        self.parent.push(at);
        self.needs_count.push(Vec::new());
        self.forbids_count.push(Vec::new());
        at
    }

    /// The representative of `at`'s component: its earliest-declared member.
    fn root(&mut self, at: usize) -> usize {
        let mut root = at;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        let mut walker = at;
        while self.parent[walker] != root {
            walker = mem::replace(&mut self.parent[walker], root);
        }
        root
    }
}

#[derive(Debug, Clone)]
struct Verdict<W> {
    arity: Arity,
    needs: Vec<W>,
    forbids: Vec<W>,
}

/// The closed answer: each family's [`Arity`] and the facts behind it.
#[derive(Debug, Clone)]
pub struct Sharing<F, W> {
    index: HashMap<F, usize>,
    families: Vec<F>,
    verdicts: Vec<Verdict<W>>,
}

impl<F: Eq + Hash, W> Sharing<F, W> {
    /// The arity of `family`; a family nothing was filed against is [`Arity::Sole`].
    pub fn arity(&self, family: &F) -> Arity {
        self.verdict(family).map_or(Arity::Sole, |v| v.arity)
    }

    /// The sorted facts that made `family` need counting, shared by its whole
    /// component.
    pub fn reasons_to_count(&self, family: &F) -> &[W] {
        self.verdict(family).map_or(&[], |v| v.needs.as_slice())
    }

    /// The sorted facts that forbid counting `family`.
    pub fn obstacles(&self, family: &F) -> &[W] {
        self.verdict(family).map_or(&[], |v| v.forbids.as_slice())
    }

    /// Every declared family, in the order it was first declared.
    pub fn families(&self) -> impl Iterator<Item = &F> {
        self.families.iter()
    }

    fn verdict(&self, family: &F) -> Option<&Verdict<W>> {
        self.index.get(family).and_then(|&at| self.verdicts.get(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Ledger = SharingLedger<&'static str, u32>;

    const HERE: u32 = 1;
    const THERE: u32 = 2;
    const SITE_A: u32 = 10;
    const SITE_B: u32 = 20;

    #[test]
    fn test_a_family_nothing_was_filed_against_is_sole() {
        let sharing = Ledger::new().close();
        assert_eq!(sharing.arity(&"Item"), Arity::Sole);
        assert!(sharing.reasons_to_count(&"Item").is_empty());
    }

    #[test]
    fn test_a_fresh_or_moved_store_never_counts() {
        let mut ledger = Ledger::new();
        ledger.store(&HERE, "Item", Source::Fresh, SITE_A);
        ledger.store(&HERE, "Item", Source::Moved, SITE_B);
        let sharing = ledger.close();
        assert_eq!(sharing.arity(&"Item"), Arity::Sole);
        assert_eq!(sharing.families().collect::<Vec<_>>(), vec![&"Item"]);
    }

    #[test]
    fn test_a_store_read_from_another_place_counts_with_its_witness() {
        let mut ledger = Ledger::new();
        ledger.store(&HERE, "Item", Source::Place(THERE), SITE_A);
        let sharing = ledger.close();
        assert_eq!(sharing.arity(&"Item"), Arity::Counted);
        assert_eq!(sharing.reasons_to_count(&"Item"), &[SITE_A]);
    }

    #[test]
    fn test_a_self_assignment_adds_no_holder() {
        let mut ledger = Ledger::new();
        ledger.store(&HERE, "Item", Source::Place(HERE), SITE_A);
        assert_eq!(ledger.close().arity(&"Item"), Arity::Sole);
    }

    #[test]
    fn test_united_families_are_counted_together() {
        let mut ledger = Ledger::new();
        ledger.unite("Base", "Derived");
        ledger.store(&HERE, "Derived", Source::Place(THERE), SITE_A);
        let sharing = ledger.close();
        assert_eq!(sharing.arity(&"Base"), Arity::Counted);
        assert_eq!(sharing.reasons_to_count(&"Base"), &[SITE_A]);
    }

    #[test]
    fn test_uniting_after_the_fact_still_spreads_the_count() {
        let mut ledger = Ledger::new();
        ledger.store(&HERE, "Derived", Source::Place(THERE), SITE_A);
        ledger.unite("Base", "Derived");
        assert_eq!(ledger.close().arity(&"Base"), Arity::Counted);
    }

    #[test]
    fn test_a_family_apart_from_a_counted_one_stays_sole() {
        let mut ledger = Ledger::new();
        ledger.store(&HERE, "Item", Source::Place(THERE), SITE_A);
        ledger.declare("Other");
        assert_eq!(ledger.close().arity(&"Other"), Arity::Sole);
    }

    #[test]
    fn test_a_forbidden_family_that_needs_a_count_is_unrepresentable() {
        let mut ledger = Ledger::new();
        ledger.forbid("Item", SITE_B);
        ledger.store(&HERE, "Item", Source::Place(THERE), SITE_A);
        let sharing = ledger.close();
        assert_eq!(sharing.arity(&"Item"), Arity::Unrepresentable);
        assert_eq!(sharing.obstacles(&"Item"), &[SITE_B]);
    }

    #[test]
    fn test_a_forbidden_family_that_needs_nothing_stays_sole() {
        let mut ledger = Ledger::new();
        ledger.forbid("Item", SITE_B);
        assert_eq!(ledger.close().arity(&"Item"), Arity::Sole);
    }

    #[test]
    fn test_the_verdict_does_not_depend_on_the_order_of_filing() {
        let facts: [(&'static str, &'static str); 2] = [("Base", "Derived"), ("Derived", "Leaf")];
        let mut forward = Ledger::new();
        let mut backward = Ledger::new();
        for (a, b) in facts {
            forward.unite(a, b);
        }
        for (a, b) in facts.into_iter().rev() {
            backward.unite(a, b);
        }
        forward.store(&HERE, "Leaf", Source::Place(THERE), SITE_B);
        forward.store(&HERE, "Base", Source::Place(THERE), SITE_A);
        backward.store(&HERE, "Base", Source::Place(THERE), SITE_A);
        backward.store(&HERE, "Leaf", Source::Place(THERE), SITE_B);
        let (forward, backward) = (forward.close(), backward.close());
        for family in ["Base", "Derived", "Leaf"] {
            assert_eq!(forward.arity(&family), backward.arity(&family));
            assert_eq!(
                forward.reasons_to_count(&family),
                backward.reasons_to_count(&family)
            );
        }
    }

    #[test]
    fn test_witnesses_are_sorted_and_deduplicated() {
        let mut ledger = Ledger::new();
        ledger.store(&HERE, "Item", Source::Place(THERE), SITE_B);
        ledger.store(&HERE, "Item", Source::Place(THERE), SITE_A);
        ledger.store(&HERE, "Item", Source::Place(THERE), SITE_B);
        assert_eq!(ledger.close().reasons_to_count(&"Item"), &[SITE_A, SITE_B]);
    }

    #[test]
    fn test_families_are_listed_in_the_order_they_were_declared() {
        let mut ledger = Ledger::new();
        ledger.declare("b");
        ledger.declare("a");
        ledger.declare("b");
        assert_eq!(
            ledger.close().families().copied().collect::<Vec<_>>(),
            vec!["b", "a"]
        );
    }

    #[test]
    fn test_a_forbid_on_one_family_reaches_the_family_it_was_united_with() {
        let mut ledger = Ledger::new();
        ledger.forbid("Derived", SITE_B);
        ledger.store(&HERE, "Base", Source::Place(THERE), SITE_A);
        ledger.unite("Base", "Derived");
        let sharing = ledger.close();
        assert_eq!(sharing.arity(&"Base"), Arity::Unrepresentable);
        assert_eq!(sharing.arity(&"Derived"), Arity::Unrepresentable);
        assert_eq!(sharing.obstacles(&"Derived"), &[SITE_B]);
    }

    #[test]
    fn test_a_forbid_filed_after_uniting_lands_on_the_whole_component() {
        // The write goes through the root; a forbid keyed on the absorbed index
        // would leave the surviving family looking representable.
        let mut ledger = Ledger::new();
        ledger.unite("Base", "Derived");
        ledger.require_count("Base", SITE_A);
        ledger.forbid("Derived", SITE_B);
        assert_eq!(
            ledger.close().arity(&"Base"),
            Arity::Unrepresentable,
            "the obstacle filed on the absorbed family binds the survivor"
        );
    }

    #[test]
    fn test_unite_chains_through_an_intermediate_family() {
        let mut ledger = Ledger::new();
        ledger.unite("A", "B");
        ledger.unite("B", "C");
        ledger.store(&HERE, "C", Source::Place(THERE), SITE_A);
        assert_eq!(
            ledger.close().arity(&"A"),
            Arity::Counted,
            "a count reaches the head of a chain of unions"
        );
    }

    #[test]
    fn test_reasons_are_pooled_from_both_sides_of_a_union() {
        let mut ledger = Ledger::new();
        ledger.store(&HERE, "Base", Source::Place(THERE), SITE_A);
        ledger.store(&HERE, "Derived", Source::Place(THERE), SITE_B);
        ledger.unite("Base", "Derived");
        assert_eq!(
            ledger.close().reasons_to_count(&"Base"),
            &[SITE_A, SITE_B],
            "the absorbed family's reasons join the survivor's"
        );
    }

    #[test]
    fn test_repeated_unites_neither_drop_nor_restate_a_reason() {
        let mut ledger = Ledger::new();
        ledger.store(&HERE, "Derived", Source::Place(THERE), SITE_A);
        ledger.unite("Base", "Derived");
        ledger.unite("Base", "Derived");
        ledger.unite("Derived", "Derived");
        let sharing = ledger.close();
        assert_eq!(sharing.reasons_to_count(&"Base"), &[SITE_A]);
        assert_eq!(sharing.reasons_to_count(&"Derived"), &[SITE_A]);
    }

    #[test]
    fn test_a_later_fresh_store_does_not_lower_a_counted_family() {
        let mut ledger = Ledger::new();
        ledger.store(&HERE, "Item", Source::Place(THERE), SITE_A);
        ledger.store(&HERE, "Item", Source::Fresh, SITE_B);
        ledger.store(&HERE, "Item", Source::Moved, SITE_B);
        let sharing = ledger.close();
        assert_eq!(
            sharing.arity(&"Item"),
            Arity::Counted,
            "nothing filed later lowers an arity"
        );
        assert_eq!(sharing.reasons_to_count(&"Item"), &[SITE_A]);
    }

    #[test]
    fn test_obstacles_are_sorted_and_deduplicated() {
        let mut ledger = Ledger::new();
        ledger.forbid("Item", SITE_B);
        ledger.forbid("Item", SITE_A);
        ledger.forbid("Item", SITE_B);
        ledger.require_count("Item", SITE_A);
        assert_eq!(
            ledger.close().obstacles(&"Item"),
            &[SITE_A, SITE_B],
            "the report is byte-stable whatever the filing order"
        );
    }

    #[test]
    fn test_unite_declares_both_families_in_the_order_they_are_named() {
        let mut ledger = Ledger::new();
        ledger.unite("Derived", "Base");
        let sharing = ledger.close();
        assert_eq!(
            sharing.families().copied().collect::<Vec<_>>(),
            vec!["Derived", "Base"]
        );
        assert_eq!(sharing.arity(&"Base"), Arity::Sole);
    }

    #[test]
    fn test_require_count_is_the_same_fact_as_a_place_store() {
        let mut direct = Ledger::new();
        direct.require_count("Item", SITE_A);
        let mut via_store = Ledger::new();
        via_store.store(&HERE, "Item", Source::Place(THERE), SITE_A);
        assert_eq!(
            direct.close().arity(&"Item"),
            via_store.close().arity(&"Item")
        );
    }
}

//! Which names a value read through a name may reach.
//!
//! # Role in the pipeline
//!
//! [`Backings`](super::Backings) says two names *are* one storage. This is the
//! weaker fact beside it: a name whose value may point **into** storage another
//! name owns — a projection parked in a local, a pattern binder reading a
//! payload in place, a second name for a counted object. Such a name owes no
//! release, which is exactly what hides it: an exit that hands it out reads a
//! name with nothing to release, while the owner it points into is released on
//! the way out.
//!
//! A consumer that keeps this relation per kind, each with its own map and its
//! own transitive walk, has as many closures to keep right as it has kinds.
//! [`Reach`] is the one relation and the one closure.
//!
//! # Entry / exit invariants
//!
//! Entry: edges are recorded as the consumer meets the declarations that state
//! them, in any order.
//!
//! Exit: no name reaches itself by a recorded edge, a name with no source holds
//! no entry, and [`Reach::close`] terminates on every relation, cyclic ones
//! included, adding exactly the names reachable from the seed.
//!
//! Language-agnostic (R-09): the name is a caller generic. Nothing here
//! names an Axle type.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// `name → the names whose storage a value read through it may be`.
#[derive(Debug, Clone)]
pub struct Reach<K> {
    sources: HashMap<K, HashSet<K>>,
}

impl<K> Default for Reach<K> {
    fn default() -> Self {
        Self {
            sources: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash + Clone> Reach<K> {
    /// A relation in which no name reaches another.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that a value read through `name` may be storage one of `sources`
    /// owns, and answer whether anything was added.
    ///
    /// `name` is dropped from its own sources: a name is not its own alias, and
    /// an edge onto itself would say nothing an exit can act on. A name left
    /// with no source is not recorded at all, so a consumer may ask this of
    /// every declaration and pay only for the ones that reach something.
    pub fn record(&mut self, name: K, sources: impl IntoIterator<Item = K>) -> bool {
        let sources: Vec<K> = sources
            .into_iter()
            .filter(|source| *source != name)
            .collect();
        if sources.is_empty() {
            return false;
        }
        let known = self.sources.entry(name).or_default();
        let before = known.len();
        known.extend(sources);
        known.len() != before
    }

    /// Record that `name` was bound again: a value read through it may be storage
    /// one of `sources` owns, and nothing it reached before.
    ///
    /// A name read from `name` earlier still reads what `name` held then, so what
    /// `name` leaves behind goes to each of them first.
    ///
    /// ```text
    ///   u = t;  w = u;      w ──► u ──► t
    ///   u = v;              w ──► u ──► v
    ///                       └───────────► t
    /// ```
    pub fn rebind(&mut self, name: K, sources: impl IntoIterator<Item = K>) {
        if let Some(left) = self.sources.remove(&name) {
            for (reader, read) in &mut self.sources {
                if read.contains(&name) {
                    read.extend(left.iter().filter(|source| *source != reader).cloned());
                }
            }
        }
        self.record(name, sources);
    }

    /// Record that what `source` held now lies under `kept` too: every name read out of
    /// `source` may be reading `kept`.
    ///
    /// ```text
    ///   n = p.node;            n ──► p
    ///   kept = p;  p = v;      n ──► p, kept
    /// ```
    pub fn extend_readers(&mut self, source: &K, kept: &K) {
        for (reader, read) in &mut self.sources {
            if read.contains(source) && reader != kept {
                read.insert(kept.clone());
            }
        }
    }

    /// Drop from `name`'s sources every one `unreachable` accepts — a source
    /// no value computed from it can name.
    pub fn withdraw(&mut self, name: &K, mut unreachable: impl FnMut(&K) -> bool) {
        let Some(sources) = self.sources.get_mut(name) else {
            return;
        };
        sources.retain(|source| !unreachable(source));
        if sources.is_empty() {
            self.sources.remove(name);
        }
    }

    /// The names `name` reaches by one recorded edge.
    pub fn sources_of(&self, name: &K) -> impl Iterator<Item = &K> + '_ {
        self.sources.get(name).into_iter().flatten()
    }

    /// `true` when no name reaches another.
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Add to `seed` every name reachable from one already in it.
    ///
    /// Each name is expanded once, so a cyclic relation — a loop body's
    /// declaration may read a name declared later in the same walk — drains
    /// instead of spinning.
    pub fn close(&self, seed: &mut HashSet<K>) {
        let mut pending: Vec<K> = seed.iter().cloned().collect();
        while let Some(name) = pending.pop() {
            for source in self.sources_of(&name) {
                if seed.insert(source.clone()) {
                    pending.push(source.clone());
                }
            }
        }
    }

    /// `seed` with every name reachable from it.
    pub fn closure_of(&self, seed: impl IntoIterator<Item = K>) -> HashSet<K> {
        let mut closed: HashSet<K> = seed.into_iter().collect();
        self.close(&mut closed);
        closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[u32]) -> HashSet<u32> {
        names.iter().copied().collect()
    }

    fn relation(edges: &[(u32, &[u32])]) -> Reach<u32> {
        let mut reach = Reach::new();
        for (name, sources) in edges {
            reach.record(*name, sources.iter().copied());
        }
        reach
    }

    #[test]
    fn test_close_reaches_the_owner_behind_a_relaying_name() {
        let reach = relation(&[(1, &[0])]);
        assert_eq!(reach.closure_of([1]), set(&[0, 1]));
    }

    #[test]
    fn test_close_follows_a_chain_of_relays() {
        let reach = relation(&[(1, &[0]), (2, &[1])]);
        assert_eq!(reach.closure_of([2]), set(&[0, 1, 2]));
    }

    #[test]
    fn test_close_leaves_an_unrelated_name_alone() {
        let reach = relation(&[(1, &[0])]);
        assert_eq!(reach.closure_of([5]), set(&[5]));
    }

    #[test]
    fn test_close_of_nothing_is_nothing() {
        let reach = relation(&[(1, &[0])]);
        assert!(reach.closure_of([]).is_empty());
    }

    /// The cyclic case: two names recorded as sources of each other.
    #[test]
    fn test_close_terminates_on_a_cycle() {
        let reach = relation(&[(1, &[2]), (2, &[1]), (2, &[0])]);
        assert_eq!(reach.closure_of([1]), set(&[0, 1, 2]));
    }

    #[test]
    fn test_rebind_forgets_what_the_name_reached_before() {
        let mut reach = relation(&[(1, &[0])]);
        reach.rebind(1, [5]);
        assert_eq!(reach.closure_of([1]), set(&[1, 5]));
        reach.rebind(1, []);
        assert!(reach.is_empty());
    }

    /// `w = u; u = v;`: `w` still reads what `u` held.
    #[test]
    fn test_rebind_leaves_an_earlier_reader_what_the_name_held() {
        let mut reach = relation(&[(1, &[0]), (2, &[1]), (3, &[2])]);
        reach.rebind(1, [5]);
        let read = reach.closure_of([3]);
        assert!(read.contains(&0), "{read:?}");
        reach.rebind(2, []);
        let read = reach.closure_of([3]);
        assert!(read.contains(&0), "{read:?}");
    }

    /// Two names that read each other: neither becomes its own source.
    #[test]
    fn test_rebind_in_a_cycle_leaves_no_name_reaching_itself() {
        let mut reach = relation(&[(1, &[2, 0]), (2, &[1])]);
        reach.rebind(1, [2]);
        assert!(reach.sources_of(&2).all(|source| *source != 2));
        assert_eq!(reach.closure_of([2]), set(&[0, 1, 2]));
    }

    #[test]
    fn test_extend_readers_reaches_the_value_under_its_other_name() {
        let mut reach = relation(&[(1, &[0]), (2, &[1]), (3, &[9])]);
        reach.extend_readers(&0, &7);
        assert_eq!(reach.closure_of([2]), set(&[0, 1, 2, 7]));
        assert_eq!(
            reach.closure_of([3]),
            set(&[3, 9]),
            "another owner's reader"
        );
    }

    #[test]
    fn test_extend_readers_leaves_no_name_reaching_itself() {
        let mut reach = relation(&[(7, &[0])]);
        reach.extend_readers(&0, &7);
        assert_eq!(reach.closure_of([7]), set(&[0, 7]));
        reach.extend_readers(&5, &7);
        assert_eq!(reach.closure_of([5]), set(&[5]), "nobody read it");
    }

    #[test]
    fn test_record_drops_the_edge_of_a_name_onto_itself() {
        let mut reach = Reach::new();
        assert!(!reach.record(1, [1]), "nothing but the self edge");
        assert!(reach.is_empty(), "a name with no source holds no entry");
        assert!(reach.record(1, [1, 0]));
        assert_eq!(reach.sources_of(&1).copied().collect::<Vec<_>>(), vec![0]);
    }

    #[test]
    fn test_record_answers_whether_it_added_an_edge() {
        let mut reach = Reach::new();
        assert!(reach.record(1, [0]));
        assert!(!reach.record(1, [0]), "the edge was already recorded");
        assert!(reach.record(1, [3]));
    }

    #[test]
    fn test_record_accumulates_the_sources_of_one_name() {
        let reach = relation(&[(1, &[0]), (1, &[3])]);
        assert_eq!(reach.closure_of([1]), set(&[0, 1, 3]));
    }

    #[test]
    fn test_withdraw_removes_only_the_named_sources() {
        let mut reach = relation(&[(1, &[0, 3])]);
        reach.withdraw(&1, |source| *source == 3);
        assert_eq!(reach.closure_of([1]), set(&[0, 1]));
    }

    #[test]
    fn test_withdraw_of_the_last_source_forgets_the_name() {
        let mut reach = relation(&[(1, &[0])]);
        reach.withdraw(&1, |_| true);
        assert!(reach.is_empty());
        assert_eq!(reach.closure_of([1]), set(&[1]));
    }

    #[test]
    fn test_withdraw_on_an_unrecorded_name_changes_nothing() {
        let mut reach = relation(&[(1, &[0])]);
        reach.withdraw(&9, |_| true);
        assert_eq!(reach.closure_of([1]), set(&[0, 1]));
    }

    /// Over every relation on a few names: closing is idempotent, it only adds,
    /// and what it adds is exactly what a step-by-step walk reaches.
    #[test]
    fn test_close_is_the_least_set_holding_the_seed_and_its_sources() {
        const NAMES: u32 = 4;
        const EDGES: u32 = NAMES * NAMES;
        let mut grew = 0;
        for mask in 0u32..(1 << EDGES) {
            let mut reach = Reach::new();
            for edge in (0..EDGES).filter(|edge| mask & (1 << edge) != 0) {
                reach.record(edge / NAMES, [edge % NAMES]);
            }
            for start in 0..NAMES {
                let closed = reach.closure_of([start]);
                assert!(closed.contains(&start), "closing dropped the seed");
                assert_eq!(reach.closure_of(closed.iter().copied()), closed);
                for name in &closed {
                    for source in reach.sources_of(name) {
                        assert!(closed.contains(source), "a source was left out");
                    }
                }
                let stepwise = (0..NAMES).fold(set(&[start]), |reached, _| {
                    let mut next = reached.clone();
                    for name in &reached {
                        next.extend(reach.sources_of(name).copied());
                    }
                    next
                });
                assert_eq!(closed, stepwise, "closing reached more than a walk does");
                if closed.len() > 1 {
                    grew += 1;
                }
            }
        }
        assert!(
            grew > 0,
            "no relation reached anything: the property checked nothing"
        );
    }

    #[test]
    fn test_closure_of_several_seeds_adds_the_sources_of_each() {
        let reach = relation(&[(1, &[0]), (5, &[6])]);
        assert_eq!(reach.closure_of([1, 5]), set(&[0, 1, 5, 6]));
    }

    #[test]
    fn test_record_of_no_sources_creates_no_entry() {
        let mut reach: Reach<u32> = Reach::new();
        assert!(!reach.record(1, Vec::new()));
        assert!(reach.is_empty());
    }

    #[test]
    fn test_record_keeps_one_edge_for_a_source_repeated_in_one_call() {
        let mut reach: Reach<u32> = Reach::new();
        assert!(reach.record(1, [0, 0]));
        assert_eq!(reach.sources_of(&1).count(), 1);
    }

    #[test]
    fn test_close_follows_a_three_cycle_out_to_its_exit() {
        let reach = relation(&[(1, &[2]), (2, &[3]), (3, &[1, 0])]);
        assert_eq!(reach.closure_of([1]), set(&[0, 1, 2, 3]));
    }

    #[test]
    fn test_a_withdrawn_edge_can_be_recorded_again() {
        let mut reach = relation(&[(1, &[0])]);
        reach.withdraw(&1, |_| true);
        assert!(reach.record(1, [0]), "the forgotten edge is new again");
        assert_eq!(reach.closure_of([1]), set(&[0, 1]));
    }
}

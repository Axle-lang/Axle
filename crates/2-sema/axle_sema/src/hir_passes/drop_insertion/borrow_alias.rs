//! Which local names storage another local owns.
//!
//! `let d = h.field();` binds `d` to the buffer `h`'s field already holds, not
//! to a new one. `return d` then hands that buffer to the caller while `h`'s
//! scope-exit teardown frees it on the way out, and the caller reads — and
//! writes — a block the allocator has since handed to the next `malloc`.
//! Nothing goes red: the exit's "what may alias the result" set reads the
//! *returned expression*, finds `d`, and cannot see `h`. The relation is in
//! `d`'s declaration, one statement earlier.
//!
//! Written `return h.field();` the same program is safe, because that set sees
//! `h` in the expression it is handed. So the two spellings of one intent fell
//! on opposite sides — one leaked the receiver, the other corrupted the heap.
//! Recording the relation at the `let` makes them agree, and agreeing costs
//! what the safe spelling already costs: `h` is not released, so it leaks
//! until the callee's return is *proven* fresh ([`super::returns_fresh`]) or
//! the escape itself is refused. Every other conservatism in this pass errs in
//! that direction; the one it replaces did not.

use std::collections::{HashMap, HashSet};

use axle_hir::LocalId;

/// `local → the locals whose storage a value read through it may be`.
#[derive(Debug, Default)]
pub(super) struct BorrowAliases {
    of: HashMap<LocalId, HashSet<LocalId>>,
}

impl BorrowAliases {
    /// Record that a value read through `local` may name storage one of
    /// `sources` owns. `local` is dropped from its own set — a binding is not
    /// its own alias — and a binding left with no source is not recorded at
    /// all: the caller asks this of every declaration, and most of them name
    /// nothing an exit has to keep alive.
    pub(super) fn record(&mut self, local: LocalId, sources: HashSet<LocalId>) {
        let sources: HashSet<LocalId> = sources.into_iter().filter(|id| *id != local).collect();
        if sources.is_empty() {
            return;
        }
        self.of.entry(local).or_default().extend(sources);
    }

    /// Add to `seed` every local reachable from one already in it.
    ///
    /// A worklist rather than a recursion, because the relation can cycle: a
    /// loop body's declaration may read a local declared later in the same
    /// walk. `seed` is the visited set and only grows, so this terminates.
    pub(super) fn expand(&self, seed: &mut HashSet<LocalId>) {
        let mut pending: Vec<LocalId> = seed.iter().copied().collect();
        while let Some(local) = pending.pop() {
            let Some(sources) = self.of.get(&local) else {
                continue;
            };
            for source in sources {
                if seed.insert(*source) {
                    pending.push(*source);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ids: &[u32]) -> HashSet<LocalId> {
        ids.iter().copied().map(LocalId::new).collect()
    }

    #[test]
    fn test_expand_reaches_the_receiver_behind_a_relaying_local() {
        let mut aliases = BorrowAliases::default();
        aliases.record(LocalId::new(1), set(&[0]));
        let mut seed = set(&[1]);
        aliases.expand(&mut seed);
        assert_eq!(seed, set(&[0, 1]));
    }

    #[test]
    fn test_expand_follows_a_chain_of_relays() {
        let mut aliases = BorrowAliases::default();
        aliases.record(LocalId::new(1), set(&[0]));
        aliases.record(LocalId::new(2), set(&[1]));
        let mut seed = set(&[2]);
        aliases.expand(&mut seed);
        assert_eq!(seed, set(&[0, 1, 2]));
    }

    #[test]
    fn test_record_of_a_self_reference_adds_nothing() {
        let mut aliases = BorrowAliases::default();
        aliases.record(LocalId::new(3), set(&[3]));
        let mut seed = set(&[3]);
        aliases.expand(&mut seed);
        assert_eq!(seed, set(&[3]));
    }

    #[test]
    fn test_expand_over_a_cycle_terminates() {
        let mut aliases = BorrowAliases::default();
        aliases.record(LocalId::new(1), set(&[2]));
        aliases.record(LocalId::new(2), set(&[1]));
        let mut seed = set(&[1]);
        aliases.expand(&mut seed);
        assert_eq!(seed, set(&[1, 2]));
    }

    #[test]
    fn test_expand_of_an_unrecorded_local_is_unchanged() {
        let aliases = BorrowAliases::default();
        let mut seed = set(&[5]);
        aliases.expand(&mut seed);
        assert_eq!(seed, set(&[5]));
    }
}

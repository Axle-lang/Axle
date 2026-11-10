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
//! until the callee's return is *proven* fresh (`program::returns_fresh`) or
//! the escape itself is refused. Every other conservatism in this pass errs in
//! that direction; the one it replaces did not.

//!
//! A `match` states the same relation without a `let`. A pattern binder is a
//! projection of the scrutinee: `Slot::Full(g)` reads the payload out of the
//! scrutinee's storage, so a value read through `g` may be that payload. The
//! one binder for which it is not is a payload binder the partial move gave
//! the payload to (`HirLocal::binder_owns_payload`): the scrutinee's slot is
//! cleared for it, and what it names is no longer the scrutinee's. Seeding the
//! relation from the patterns is what lets an exit stop keeping a scrutinee
//! alive for having been scrutinised, and keep it exactly when a value still
//! names its storage.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirMatch, LocalId};

use axle_sema_kernel::dataflow;

/// `local → the locals whose storage a value read through it may be`.
#[derive(Debug, Default)]
pub(in super::super) struct BorrowAliases {
    of: HashMap<LocalId, HashSet<LocalId>>,
}

/// The walk that seeds [`BorrowAliases`] from a body's `match` patterns.
struct PatternBinders<'a> {
    aliases: BorrowAliases,
    /// The payload binders a partial move made the owner of what they bind.
    payload_owners: &'a HashSet<LocalId>,
}

impl PatternBinders<'_> {
    /// Record each read-only binder of `matched` as naming the storage of the
    /// local it scrutinises. A scrutinee that is not a bare local has no
    /// binding to keep alive, and its match says nothing here.
    fn note(&mut self, matched: &HirMatch) {
        let Some(scrutinee) = matched.scrutinised_local() else {
            return;
        };
        for arm in &matched.arms {
            for binder in arm.pattern.bound_locals() {
                if self.payload_owners.contains(&binder) {
                    continue;
                }
                self.aliases.record(binder, HashSet::from([scrutinee]));
            }
        }
    }
}

impl HirVisit for PatternBinders<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Match(matched) = &expr.kind {
            self.note(matched);
        }
        walk_hir_expr(self, expr);
    }
}

impl BorrowAliases {
    /// The relations `body`'s patterns state before any declaration is read:
    /// every pattern binder names the storage of the local its `match`
    /// scrutinises, except a payload binder in `payload_owners`.
    pub(in super::super) fn of_pattern_binders(
        body: &HirBlock,
        payload_owners: &HashSet<LocalId>,
    ) -> Self {
        let mut binders = PatternBinders {
            aliases: Self::default(),
            payload_owners,
        };
        binders.visit_block(body);
        binders.aliases
    }

    /// Record that a value read through `local` may name storage one of
    /// `sources` owns. `local` is dropped from its own set — a binding is not
    /// its own alias — and a binding left with no source is not recorded at
    /// all: the caller asks this of every declaration, and most of them name
    /// nothing an exit has to keep alive.
    pub(in super::super) fn record(&mut self, local: LocalId, sources: HashSet<LocalId>) {
        let sources: HashSet<LocalId> = sources.into_iter().filter(|id| *id != local).collect();
        if sources.is_empty() {
            return;
        }
        self.of.entry(local).or_default().extend(sources);
    }

    /// Drop from `local`'s sources every one `named_by_no_value` holds.
    ///
    /// For a source no value computed from it can name: a `string` accumulator
    /// is only ever read by copying its bytes, so recording it as a source
    /// would keep it alive at an exit for a value that does not reach it.
    pub(in super::super) fn withdraw(
        &mut self,
        local: LocalId,
        named_by_no_value: impl Fn(LocalId) -> bool,
    ) {
        if let Some(sources) = self.of.get_mut(&local) {
            sources.retain(|source| !named_by_no_value(*source));
            if sources.is_empty() {
                self.of.remove(&local);
            }
        }
    }

    /// Add to `seed` every local reachable from one already in it.
    ///
    /// The kernel worklist, not a hand-rolled one: it enqueues each local at
    /// most once, so the cyclic case — a loop body's declaration may read a
    /// local declared later in the same walk — drains instead of spinning.
    pub(in super::super) fn expand(&self, seed: &mut HashSet<LocalId>) {
        let reached = dataflow::propagate(seed.iter().map(|l| l.0), |n| {
            self.of
                .get(&LocalId::new(n))
                .into_iter()
                .flatten()
                .map(|l| l.0)
        });
        seed.extend(reached.into_iter().map(LocalId::new));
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
    fn test_withdraw_drops_only_the_named_sources() {
        let mut aliases = BorrowAliases::default();
        aliases.record(LocalId::new(2), set(&[0, 1]));
        aliases.withdraw(LocalId::new(2), |source| source == LocalId::new(0));
        let mut seed = set(&[2]);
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

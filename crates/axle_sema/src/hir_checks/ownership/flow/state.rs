//! Lattice state for the flow-sensitive ownership tracker.
//!
//! Defines the binding key (a typed `Local(N)` / `Param(N)` enum),
//! the per-binding `BindingState`, the per-fn `State` map, the
//! lattice `meet` for branch joins, and the `seed_params` helper
//! that produces the entry state from a function's parameter list.

use crate::error::SemanticError;
use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use std::collections::{HashMap, HashSet};

/// Typed key for the binding state map.
/// `BindingKey::{Local, Param}` carries the binding's id and kind
/// at every call site without bias arithmetic.
// `Ord` so `tracker::emit_refcount_imbalance` can collect keys into
// a `BTreeSet` and emit E0508 diagnostics in a deterministic order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum BindingKey {
    Local(u32),
    Param(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BindingState {
    LiveOwned,
    LiveBorrow,
    Consumed {
        at: Span,
    },
    Dropped {
        at: Span,
    },
    /// Branch join where one path consumed and another didn't.
    /// Carries the consume span for diagnostic context.
    MaybeConsumed {
        at: Span,
    },
}

impl BindingState {
    pub(super) fn is_readable(self) -> bool {
        matches!(self, BindingState::LiveOwned | BindingState::LiveBorrow)
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct State {
    binds: HashMap<BindingKey, BindingState>,
}

impl State {
    pub(super) fn get(&self, key: BindingKey) -> Option<BindingState> {
        self.binds.get(&key).copied()
    }

    pub(super) fn set(&mut self, key: BindingKey, s: BindingState) {
        self.binds.insert(key, s);
    }

    /// Drop every `Local(id)` entry whose id appears in `locals`.
    /// Used by the loop fixpoint to discard scope-local bindings
    /// declared inside the body before joining with the entry
    /// state. Without this, a `let b = ...; consume(b);` shape
    /// inside a loop leaves `b: Consumed` (or `MaybeConsumed`) at
    /// the end of iter N; iter N+1's `prev` carries that state,
    /// and the meet against the freshly-rebound `b` widens to
    /// `MaybeConsumed` even though each iteration's `b` is a
    /// distinct semantic binding. Forgetting body-locals before
    /// the meet keeps the analyser aligned with that intent.
    pub(super) fn forget_local_keys(&mut self, locals: &[u32]) {
        for &id in locals {
            self.binds.remove(&BindingKey::Local(id));
        }
    }

    /// Branch-join meet. For every key present in either side, decide
    /// the merged state per the lattice. Bindings only present on one
    /// side keep their state.
    pub(super) fn meet(&self, other: &State) -> State {
        let mut out = State::default();
        let keys = self
            .binds
            .keys()
            .chain(other.binds.keys())
            .copied()
            .collect::<HashSet<_>>();
        for k in keys {
            let merged = match (self.get(k), other.get(k)) {
                (None, None) => continue,
                (Some(a), Some(b)) if a == b => a,
                // Consume on one side + readable on the other → MaybeConsumed.
                (Some(BindingState::Consumed { at }), Some(b)) if b.is_readable() => {
                    BindingState::MaybeConsumed { at }
                }
                (Some(a), Some(BindingState::Consumed { at })) if a.is_readable() => {
                    BindingState::MaybeConsumed { at }
                }
                // Drop on one side + anything else → Dropped takes
                // precedence (use-after-free already a known error).
                (Some(BindingState::Dropped { at }), _)
                | (_, Some(BindingState::Dropped { at })) => BindingState::Dropped { at },
                // MaybeConsumed sticks.
                (Some(BindingState::MaybeConsumed { at }), _)
                | (_, Some(BindingState::MaybeConsumed { at })) => {
                    BindingState::MaybeConsumed { at }
                }
                // Consumed on both branches (e.g. `if c { take(own w) }
                // else { take(own w) }`): the binding is moved on every
                // path, so it stays `Consumed`. Keep the earliest span so
                // the double-move diagnostic points at the first move.
                (
                    Some(BindingState::Consumed { at: a }),
                    Some(BindingState::Consumed { at: b }),
                ) => {
                    let at = if b.start() < a.start() { b } else { a };
                    BindingState::Consumed { at }
                }
                // One side missing, take the other.
                (None, Some(b)) => b,
                (Some(a), None) => a,
                // Both readable but distinct subtype — the only
                // construction-reachable pair is (LiveOwned,
                // LiveBorrow). Fall back to the conservative
                // `LiveBorrow` in release so a stray corruption
                // surfaces as E0504 on the next consume, not an
                // internal panic.
                (Some(a), Some(b)) => {
                    debug_assert!(
                        matches!(
                            (a, b),
                            (BindingState::LiveOwned, BindingState::LiveBorrow)
                                | (BindingState::LiveBorrow, BindingState::LiveOwned)
                        ),
                        "ownership lattice meet hit an unreachable pair: {a:?} × {b:?}"
                    );
                    BindingState::LiveBorrow
                }
            };
            out.set(k, merged);
        }
        out
    }
}

/// Produce the entry state for a function from its parameter
/// ownership annotations. `Owned` → `LiveOwned`; `Mutable` /
/// `Borrowed` → `LiveBorrow`.
pub(super) fn seed_params(params: &[axle_hir::HirParameter], state: &mut State) {
    for p in params {
        let s = match p.ownership {
            OwnershipKind::Owned => BindingState::LiveOwned,
            OwnershipKind::Mutable | OwnershipKind::Borrowed => BindingState::LiveBorrow,
        };
        state.set(BindingKey::Param(p.id.0), s);
    }
}

/// Dedupe `errors[from..]` by `(code, span)`, preserving the
/// first occurrence. Used after the loop fixpoint so a diagnostic
/// emitted on every iteration only reaches the user once.
pub(super) fn dedupe_errors_from(errors: &mut Vec<SemanticError>, from: usize) {
    if from >= errors.len() {
        return;
    }
    let mut seen = HashSet::new();
    let mut write = from;
    for read in from..errors.len() {
        let key = (errors[read].code, errors[read].span);
        if seen.insert(key) {
            errors.swap(write, read);
            write += 1;
        }
    }
    errors.truncate(write);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both branches consume the same binding at distinct call sites.
    /// The join must stay `Consumed` (not panic on the catch-all, not
    /// resurrect the binding to `LiveBorrow`) and keep the earliest span.
    #[test]
    fn meet_consumed_both_branches_stays_consumed() {
        let key = BindingKey::Local(0);
        let mut then_branch = State::default();
        then_branch.set(
            key,
            BindingState::Consumed {
                at: Span::new(10, 12),
            },
        );
        let mut else_branch = State::default();
        else_branch.set(
            key,
            BindingState::Consumed {
                at: Span::new(30, 32),
            },
        );

        let merged = then_branch.meet(&else_branch);
        match merged.get(key) {
            Some(BindingState::Consumed { at }) => assert_eq!(at.start(), 10),
            other => panic!("expected Consumed after both-branch move, got {other:?}"),
        }
    }
}

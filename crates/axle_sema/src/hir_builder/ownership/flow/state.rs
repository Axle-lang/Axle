//! Lattice state for the flow-sensitive ownership tracker.
//!
//! Defines the binding key (a typed `Local(N)` / `Param(N)` enum
//! that replaced the legacy `u64 = BIAS + id` encoding — see audit
//! L.2 / P-OWN-04), the per-binding `BindingState`, the per-fn
//! `State` map, the lattice `meet` for branch joins, and the
//! `seed_params` helper that produces the entry state from a
//! function's parameter list.

use crate::error::SemanticError;
use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use std::collections::{HashMap, HashSet};

/// Audit L.2 (P-OWN-04): typed key for the binding state map.
/// Replaces the prior `u64 = PARAM_BIAS + id` / `LOCAL_BIAS + id`
/// trick — the bias arithmetic crashed silently if the id space
/// ever exceeded the magic-number window, and the key's meaning
/// was invisible at every call site (`state.get(0x1_0000_0007)`
/// is unreadable). `BindingKey::{Local, Param}` carries the same
/// information at a fraction of the cognitive cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum BindingKey {
    Local(u32),
    Param(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BindingState {
    LiveOwned,
    LiveBorrow,
    LiveShared,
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
        matches!(
            self,
            BindingState::LiveOwned | BindingState::LiveBorrow | BindingState::LiveShared
        )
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
                // One side missing, take the other.
                (None, Some(b)) => b,
                (Some(a), None) => a,
                // Both readable but distinct subtype (LiveOwned vs LiveBorrow):
                // pick the more conservative — Borrow wins so we don't
                // accidentally allow a transfer on a path that came in
                // borrowed.
                (Some(_), Some(_)) => BindingState::LiveBorrow,
            };
            out.set(k, merged);
        }
        out
    }
}

/// Produce the entry state for a function from its parameter
/// ownership annotations. `Owned` → LiveOwned, Mutable/Borrowed →
/// LiveBorrow, Shared → LiveShared.
pub(super) fn seed_params(params: &[axle_hir::HirParameter], state: &mut State) {
    for p in params {
        let s = match p.ownership {
            OwnershipKind::Owned => BindingState::LiveOwned,
            OwnershipKind::Mutable | OwnershipKind::Borrowed => BindingState::LiveBorrow,
            OwnershipKind::Shared => BindingState::LiveShared,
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

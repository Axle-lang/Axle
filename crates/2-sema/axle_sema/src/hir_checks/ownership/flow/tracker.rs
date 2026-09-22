//! `Tracker` — bundle of read-only context + accumulators threaded
//! through every `walk_*` recursion.
//!
//! Holds:
//! - `facts` — the program's callee argument-ownership facts, read by
//!   `apply_call_consume` / `apply_alloc_consume` to decide whether an
//!   argument transfers ownership. Built once per program by the caller
//!   rather than per function, because its tables cover every callee.
//! - `local_names` / `param_names` — id → name maps so diagnostics
//!   carry user-visible identifier names rather than raw `u32`s.
//! - `params` — the current function's parameter table, so a `free(p)`
//!   can be tested against the one fact that makes it legitimate: the
//!   binding was transferred (`own`), not lent.
//! - `retain_counts` / `release_counts` — per-binding counters
//!   used for the E0508 imbalance check at function exit.
//! - `errors` — append-only diagnostic sink.

use std::collections::{BTreeSet, HashMap};

use axle_hir::{naming, HirFunction, HirParameter, HirStmt};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::state::BindingKey;
use crate::error::SemanticError;

pub(super) struct Tracker<'a> {
    pub(super) facts: &'a OwnershipFacts,
    pub(super) local_names: &'a HashMap<u32, String>,
    pub(super) param_names: &'a HashMap<u32, String>,
    /// The current function's parameters, for the one question the name
    /// map cannot answer: was this binding **transferred** to us? A
    /// `free(p)` is legitimate exactly when `p` is `own`.
    pub(super) params: &'a [HirParameter],
    pub(super) retain_counts: HashMap<BindingKey, usize>,
    pub(super) release_counts: HashMap<BindingKey, usize>,
    pub(super) errors: &'a mut Vec<SemanticError>,
    /// Stack of deferred-body frames, one per enclosing scope.
    /// `defer stmt;` pushes a clone of `stmt` onto the top frame ;
    /// `walk_block` pops the frame at scope exit and walks each
    /// deferred body in LIFO order on the post-scope state,
    /// mirroring the runtime fire order of `defer`. The clone keeps
    /// the walker free of cross-scope lifetime threading at a small
    /// per-defer cost (defer bodies are rare and shallow).
    pub(super) deferred_frames: Vec<Vec<HirStmt>>,
}

impl<'a> Tracker<'a> {
    pub(super) fn name_of(&self, key: BindingKey) -> String {
        match key {
            BindingKey::Local(id) => self
                .local_names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| naming::fallback_local_label(id)),
            BindingKey::Param(id) => self
                .param_names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| naming::fallback_param_label(id)),
        }
    }

    /// E0508 — emit one diagnostic per binding whose retain/release
    /// counts diverge over the function. Called once at function
    /// exit so the count totals are final.
    pub(super) fn emit_refcount_imbalance(&mut self, f: &HirFunction) {
        // `BTreeSet` (not `HashSet`) so multiple E0508 diagnostics
        // from the same function span keep a deterministic order —
        // `sort_errors` only re-sorts by `(span.start, code)`, the
        // insertion order here is what survives.
        let keys = self
            .retain_counts
            .keys()
            .chain(self.release_counts.keys())
            .copied()
            .collect::<BTreeSet<_>>();
        for k in keys {
            let r = self.retain_counts.get(&k).copied().unwrap_or(0);
            let d = self.release_counts.get(&k).copied().unwrap_or(0);
            if r != d {
                let name = self.name_of(k);
                self.errors
                    .push(SemanticError::refcount_imbalance(&name, r, d, f.span));
            }
        }
    }
}

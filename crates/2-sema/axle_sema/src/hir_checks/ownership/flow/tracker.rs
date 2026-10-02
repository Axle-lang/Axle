//! `Tracker` — bundle of read-only context + accumulators threaded
//! through every `walk_*` recursion.
//!
//! Holds:
//! - `facts` — the program's callee argument-ownership facts, read by
//!   `apply_call_consume` / `apply_alloc_consume` to decide whether an
//!   argument transfers ownership. Built once per program by the caller
//!   rather than per function, because its tables cover every callee.
//! - `program` — the type table, for the one name the id maps cannot
//!   answer: a field key carries the declaring type and index, and the
//!   name the source wrote for it lives there.
//! - `local_names` / `param_names` — id → name maps so diagnostics
//!   carry user-visible identifier names rather than raw `u32`s.
//! - `params` — the current function's parameter table, so a `free(p)`
//!   can be tested against the one fact that makes it legitimate: the
//!   binding was transferred (`own`), not lent.
//! - `retain_counts` / `release_counts` — per-binding counters
//!   used for the E0508 imbalance check at function exit.
//! - `errors` — append-only diagnostic sink.

use std::collections::{BTreeSet, HashMap};

use axle_diagnostics::Span;
use axle_hir::{naming, HirFunction, HirParameter, HirProgram, HirStmt};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::state::{BindingKey, State};
use crate::error::SemanticError;
use crate::hir_checks::ownership::projection::declared_field_name;

pub(super) struct Tracker<'a> {
    pub(super) facts: &'a OwnershipFacts,
    pub(super) program: &'a HirProgram,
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
    /// Every field charge already reported as E0502. A branch that returns
    /// reports and clears its charges, but the join drops that branch, so the
    /// other path still holds a charge made before the branch and would report
    /// it a second time at the next exit.
    pub(super) reported_charges: Vec<(BindingKey, Span)>,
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
            BindingKey::Field { root, chain } => {
                chain.steps().fold(self.name_of(root.key()), |place, step| {
                    let field = declared_field_name(self.program, step.owner, step.index)
                        .map(str::to_owned)
                        .unwrap_or_else(|| naming::fallback_field_label(step.index));
                    format!("{place}.{field}")
                })
            }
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

    /// E0502 — one diagnostic per field whose value left and was never put
    /// back, at the span of the transfer that took it.
    ///
    /// The field's new owner releases it, and so does the object it was read
    /// out of: two owners, one allocation, two releases — the double free the
    /// per-node checks cannot see, because nothing re-reads the field. Sorted
    /// by key so a function with several keep a deterministic order, the same
    /// reason `emit_refcount_imbalance` collects into a `BTreeSet`.
    ///
    /// Asked at a `return` and at the end of the body — every exit where every
    /// binding's teardown runs — and the charges it reported are cleared, so
    /// the code after a `return` and the end of the body do not report them
    /// again. A `throw` is not such an exit: a `catch` around it keeps the
    /// outer bindings alive, and a field refilled after it is not a fault.
    pub(super) fn leave_function(&mut self, state: &mut State) {
        self.emit_charged(state.charged_fields().collect());
        state.forget_charged_fields();
    }

    /// Leave a scope whose own locals are `locals`: report every field still
    /// charged on one of them — its object's destructor runs here and releases
    /// that field a second time — then forget the scope's bindings.
    ///
    /// Reporting only at [`Self::leave_function`] would miss these: the forget
    /// erases the charge before the exit is reached.
    pub(super) fn leave_scope(&mut self, state: &mut State, locals: &[u32]) {
        self.emit_charged(
            state
                .charged_fields()
                .filter(|(key, _)| key.is_field_of(locals))
                .collect(),
        );
        state.forget_local_keys(locals);
    }

    fn emit_charged(&mut self, mut places: Vec<(BindingKey, Span)>) {
        places.sort_by_key(|(key, _)| *key);
        places.retain(|charge| !self.reported_charges.contains(charge));
        self.reported_charges.extend(places.iter().copied());
        for (key, at) in places {
            let place = self.name_of(key);
            self.errors
                .push(SemanticError::field_transferred_while_owned(&place, at));
        }
    }
}

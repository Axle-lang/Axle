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
//! - `params` — the current function's parameter table, so a `drop p`
//!   can be tested against the one fact that makes it legitimate: the
//!   binding was transferred (`own`), not lent.
//! - `raise_scopes` — one collector per `try` block being walked, holding the
//!   lattice state at each of its raising sites: a handler is entered from any
//!   of them, so its entry state is their join.
//! - `errors` — append-only diagnostic sink.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir::{naming, CalleeReceiver, HirCallExpr, HirParameter, HirProgram, HirStmt};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::result_sources::ResultSources;

use super::binders::ScrutineeOwnedBinders;
use super::element_views::plain_binding;
use super::element_views::ElementViews;
use super::explicit_drops::ExplicitDrops;
use super::field_aliases::FieldAliases;
use super::state::{BindingKey, BindingState, State};
use crate::error::SemanticError;

/// The states at the `break` and `continue` statements of one loop turn.
#[derive(Default)]
pub(super) struct LoopJumps {
    /// Where each `break` left, to be joined into the loop's exit.
    pub(super) breaks: Vec<State>,
    /// Where each `continue` left, to be joined into the loop's latch.
    pub(super) continues: Vec<State>,
}

pub(super) struct Tracker<'a> {
    pub(super) facts: &'a OwnershipFacts,
    pub(super) program: &'a HirProgram,
    pub(super) local_names: &'a HashMap<u32, String>,
    pub(super) param_names: &'a HashMap<u32, String>,
    /// The current function's parameters, for the one question the name
    /// map cannot answer: was this binding **transferred** to us? A
    /// `drop p` is legitimate exactly when `p` is `own`.
    pub(super) params: &'a [HirParameter],
    pub(super) errors: &'a mut Vec<SemanticError>,
    /// Stack of deferred-body frames, one per enclosing scope.
    /// `defer stmt;` pushes a clone of `stmt` onto the top frame ;
    /// `walk_block` pops the frame at scope exit and walks each
    /// deferred body in LIFO order on the post-scope state,
    /// mirroring the runtime fire order of `defer`. The clone keeps
    /// the walker free of cross-scope lifetime threading at a small
    /// per-defer cost (defer bodies are rare and shallow).
    pub(super) deferred_frames: Vec<Vec<HirStmt>>,
    /// The states at the raising sites of each enclosing protected block,
    /// innermost last. A `catch` is entered from any point its `try` can raise,
    /// so its entry is the join of what this collects for that block; a nested
    /// `try` that answers its own raises keeps them off the outer handler's
    /// entry, while one with no clause hands them on.
    pub(super) raise_scopes: Vec<Vec<State>>,
    /// The jumps out of each enclosing loop being walked, innermost last. A
    /// `break` is a way to the loop's exit and a `continue` a way to its latch,
    /// so each is collected where the loop joins that side instead of flowing
    /// on into the statements after it.
    pub(super) loop_jumps: Vec<LoopJumps>,
    /// Every field charge already reported as E0502. A branch that returns
    /// reports and clears its charges, but the join drops that branch, so the
    /// other path still holds a charge made before the branch and would report
    /// it a second time at the next exit.
    pub(super) reported_charges: Vec<(BindingKey, Span)>,
    /// The `match` binders whose declared type owns storage the scrutinee also
    /// releases. A binder is a projection of the scrutinee's payload, not a
    /// copy, so any position that transfers it creates a second releaser —
    /// reported by `transfers::charge_scrutinee_owned_binder`.
    pub(super) scrutinee_owned_binders: ScrutineeOwnedBinders,
    /// The locals that are another name for a field's storage: a release
    /// through either spelling is a release of the other.
    pub(super) field_aliases: FieldAliases,
    /// Where each binding the function drops by hand is first dropped, which
    /// is the span a partial drop is reported at.
    pub(super) explicit_drops: ExplicitDrops,
    /// The loop variables that view an element a container owns: a call that
    /// may write the container releases them.
    pub(super) element_views: ElementViews,
    /// Bindings already reported as partially dropped, so one binding is one
    /// diagnostic however many exits it reaches.
    pub(super) reported_partial_drops: HashSet<BindingKey>,
    /// What each callee's result may name of its arguments, so a binding made
    /// from a call is a name for the storage it hands back.
    pub(super) sources: &'a ResultSources,
    /// The bindings whose release frees what their type names — the only ones
    /// that state or receive a dependency edge.
    pub(super) owning_bindings: HashSet<BindingKey>,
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
            BindingKey::Element { root, index } => {
                format!("{}[{index}]", self.name_of(root.key()))
            }
            BindingKey::Field { root, chain } => {
                chain.steps().fold(self.name_of(root.key()), |place, step| {
                    let field = self
                        .program
                        .declared_field_name(step.owner, step.index)
                        .map(str::to_owned)
                        .unwrap_or_else(|| naming::fallback_field_label(step.index));
                    format!("{place}.{field}")
                })
            }
        }
    }

    /// Open the raise-site collector of a protected block.
    pub(super) fn open_raise_scope(&mut self) {
        self.raise_scopes.push(Vec::new());
    }

    /// Close the innermost collector, handing back the states recorded at the
    /// raising sites it enclosed.
    pub(super) fn close_raise_scope(&mut self) -> Vec<State> {
        self.raise_scopes.pop().unwrap_or_default()
    }

    /// Record the lattice state at a raising site — one a `catch` can be
    /// entered from.
    ///
    /// Nothing is recorded when no protected block encloses the site: a raise
    /// there leaves the function, and no handler of this frame sees the state.
    pub(super) fn note_raise_site(&mut self, state: &State) {
        if let Some(scope) = self.raise_scopes.last_mut() {
            scope.push(state.clone());
        }
    }

    /// Hand a protected block's raise sites to the enclosing one — what a
    /// `try` with no clause answers for, since nothing handles them here.
    pub(super) fn note_raise_sites(&mut self, states: &[State]) {
        if let Some(scope) = self.raise_scopes.last_mut() {
            scope.extend(states.iter().cloned());
        }
    }

    /// Open the jump collector of a loop turn.
    pub(super) fn open_loop_scope(&mut self) {
        self.loop_jumps.push(LoopJumps::default());
    }

    /// Close the innermost collector, handing back the jumps the turn made.
    pub(super) fn close_loop_scope(&mut self) -> LoopJumps {
        self.loop_jumps.pop().unwrap_or_default()
    }

    /// A `break`: the state here reaches the loop's exit, and the path ends.
    pub(super) fn leave_by_break(&mut self, state: &mut State) {
        if let Some(scope) = self.loop_jumps.last_mut() {
            scope.breaks.push(state.clone());
        }
        state.leave_path();
    }

    /// A `continue`: the state here reaches the loop's latch, and the path ends.
    pub(super) fn leave_by_continue(&mut self, state: &mut State) {
        if let Some(scope) = self.loop_jumps.last_mut() {
            scope.continues.push(state.clone());
        }
        state.leave_path();
    }

    /// E0502 — one diagnostic per field whose value left and was never put
    /// back, at the span of the transfer that took it.
    ///
    /// The field's new owner releases it, and so does the object it was read
    /// out of: two owners, one allocation, two releases — the double free the
    /// per-node checks cannot see, because nothing re-reads the field. Sorted
    /// by key so a function with several keep a deterministic order.
    ///
    /// Asked at a `return` and at the end of the body — every exit where every
    /// binding's teardown runs — and the charges it reported are cleared, so
    /// the code after a `return` and the end of the body do not report them
    /// again. A `throw` is not such an exit: a `catch` around it keeps the
    /// outer bindings alive, and a field refilled after it is not a fault.
    pub(super) fn leave_function(&mut self, state: &mut State) {
        self.report_partial_drops(state, |_| true);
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
        self.report_partial_drops(
            state,
            |key| matches!(key, BindingKey::Local(id) if locals.contains(&id)),
        );
        self.emit_charged(
            state
                .charged_fields()
                .filter(|(key, _)| key.is_field_of(locals))
                .collect(),
        );
        state.forget_local_keys(locals);
    }

    /// A call that may write a container releases the elements its loop
    /// variables view: from here on each such variable is dead, as one handed
    /// to an `own` parameter is.
    pub(super) fn release_element_views(&self, call: &HirCallExpr, at: Span, state: &mut State) {
        let Some(container) = call.args.first().and_then(plain_binding) else {
            return;
        };
        let callee = self.program.callee_receiver(&call.target);
        if !callee.is_some_and(|callee| CalleeReceiver::may_write(&callee)) {
            return;
        }
        for &view in self.element_views.views_of(container) {
            let key = BindingKey::Local(view);
            if matches!(
                state.get(key),
                Some(BindingState::LiveOwned | BindingState::LiveBorrow)
            ) {
                state.set(key, BindingState::Consumed { at });
            }
        }
    }

    /// A binding dropped on some paths only, leaving through an exit: the path
    /// that did not drop it is released by nobody. Reported at the first `drop`,
    /// once per binding.
    fn report_partial_drops(&mut self, state: &State, in_scope: impl Fn(BindingKey) -> bool) {
        let mut keys: Vec<BindingKey> = state
            .whole_bindings()
            .filter(|(key, _)| in_scope(*key))
            .filter(|(_, bound)| matches!(bound, BindingState::MaybeDropped { .. }))
            .map(|(key, _)| key)
            .collect();
        keys.sort();
        for key in keys {
            let Some(at) = self.explicit_drops.span_of(key) else {
                continue;
            };
            if self.reported_partial_drops.insert(key) {
                let name = self.name_of(key);
                self.errors.push(SemanticError::conditional_drop(&name, at));
            }
        }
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

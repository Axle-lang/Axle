//! The fields a function hands its caller as a view, and the call sites that
//! keep such a view alive.
//!
//! A function that returns `recv.f` does not move the field out: the caller
//! holds a view of storage the receiver still owns. That view is harmless while
//! it lives inside one expression (`out.raw()[0]`, `h.raw().len`) and dangerous
//! once something keeps it — a store, a retained argument, a `return` — because
//! a later reassignment of the field frees the buffer under the holder.
//!
//! So returning a field disqualifies nothing by itself. The field is
//! disqualified where a call to a function that returns it has its result kept
//! ([`AccessorViews::disqualified_keys`]), in one of two ways:
//!
//! - **Kept past the function** — a store, a `return`, a retained argument, a
//!   value the callee may hand back, or a local the function reads as anything
//!   but an array in place (`raw[i]`, `raw.length`, `for (x of raw)`). The holder
//!   outlives anything this analysis follows, so the field is disqualified.
//! - **Held by a local of the function that made the call** — the view cannot
//!   outlive that function, so the field is disqualified only when the function
//!   can store into it while the view lives ([`FieldWriters::may_rebind`]).
//!
//! A whole field read straight into a local (`let s = h.slot`) is the same
//! view without the call, and is judged the same way, with one more way to lose
//! it: the holder may be released while the view lives
//! ([`FieldWriters::may_release_a_holder`]).
//!
//! Which way it errs: a kept call whose callee is not named (a trait slot, a
//! function value, a builtin) may return any viewed field, so it disqualifies
//! every one; a function whose writes cannot be bounded disqualifies every view
//! it holds — a leak, never a release under a live view.
//!
//! Entry: filled while each body is walked. Exit: read once, after the last
//! body, by the solve that decides eligibility.

use std::collections::{HashMap, HashSet};

use axle_hir::{FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, LocalId, TypeId};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::field_writers::FieldWriters;

/// A field as the HIR addresses it: `(origin class, flattened index)`.
pub(super) type FieldKey = (TypeId, u32);

/// Where a kept view comes from.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ViewSource {
    /// The result of a call to this named function.
    Callee(FunctionId),
    /// The result of a call no body can be named for.
    Unnamed,
    /// A whole field read out of a place that outlives the statement.
    Field(FieldKey),
}

impl ViewSource {
    /// The source `call_expr` is, when it is a call whose result can name
    /// storage.
    fn of_call(callees: &CalleeReturns, call_expr: &HirExpr) -> Option<Self> {
        let HirExprKind::Call(call) = &call_expr.kind else {
            return None;
        };
        if call_expr.ty.names_no_storage() {
            return None;
        }
        if let Some(callee) = callees.facts.resolve(&call.target) {
            return Some(ViewSource::Callee(FunctionId::new(callee)));
        }
        match &call.target {
            // Each may run a user body, one a failed lookup could not name.
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Function(_)
            | HirCallTarget::Method { .. } => Some(ViewSource::Unnamed),
            // These run no user body, so none can hand back a field. What they
            // are passed is kept by the argument rule, not here.
            HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Import(_) => None,
        }
    }
}

/// The views one local of a function holds.
struct HeldViews {
    /// The function whose frame holds the local.
    function: FunctionId,
    sources: Vec<ViewSource>,
    /// The local is read as something other than an array in place.
    escapes: bool,
}

/// What the walked bodies say about fields returned as views.
#[derive(Default)]
pub(super) struct AccessorViews {
    /// The fields each function returns bare, by function id.
    returned_by: HashMap<FunctionId, HashSet<FieldKey>>,
    /// The sources some holder keeps past its function.
    kept: HashSet<ViewSource>,
    /// The locals that hold a view, by `(function, local)`.
    held: HashMap<(FunctionId, LocalId), HeldViews>,
    /// The views a loop iterates, as `(function, source)`.
    iterated: Vec<(FunctionId, ViewSource)>,
}

impl AccessorViews {
    /// `function` returns field `key` as a view of its receiver.
    pub(super) fn record_return(&mut self, function: FunctionId, key: FieldKey) {
        self.returned_by.entry(function).or_default().insert(key);
    }

    /// `expr` sits where a value outlives its expression: every call whose
    /// result it can be, through a branch or a cast, and whose result can name
    /// storage, is kept past the function.
    pub(super) fn bind_result(&mut self, callees: &CalleeReturns, expr: &HirExpr) {
        for leaf in expr.value_leaves_through_casts() {
            self.kept.extend(ViewSource::of_call(callees, leaf));
        }
    }

    /// `local` of `function` is initialised from `init`: every call whose result
    /// it can be is a view the local holds.
    pub(super) fn hold_in_local(
        &mut self,
        callees: &CalleeReturns,
        function: FunctionId,
        local: LocalId,
        init: &HirExpr,
    ) {
        let sources: Vec<ViewSource> = init
            .value_leaves_through_casts()
            .into_iter()
            .filter_map(|leaf| ViewSource::of_call(callees, leaf))
            .collect();
        if sources.is_empty() {
            return;
        }
        self.held_by(function, local).sources.extend(sources);
    }

    /// `local` of `function` is initialised from the whole field `key` of `holder`:
    /// it holds a view of storage the holder releases with its destructor.
    pub(super) fn hold_field_in_local(
        &mut self,
        function: FunctionId,
        local: LocalId,
        key: FieldKey,
    ) {
        self.held_by(function, local)
            .sources
            .push(ViewSource::Field(key));
    }

    /// Every local `pattern` binds is a projection of the view `scrutinee` holds
    /// in `function`: it holds the same views, and escapes with it.
    pub(super) fn project_into_binders(
        &mut self,
        function: FunctionId,
        scrutinee: LocalId,
        binders: &[LocalId],
    ) {
        let Some(held) = self.held.get(&(function, scrutinee)) else {
            return;
        };
        let sources = held.sources.clone();
        let escapes = held.escapes;
        for binder in binders {
            let entry = self.held_by(function, *binder);
            entry.sources.extend(sources.iter().copied());
            entry.escapes |= escapes;
        }
    }

    /// The views `local` of `function` holds, opened on first use.
    fn held_by(&mut self, function: FunctionId, local: LocalId) -> &mut HeldViews {
        self.held
            .entry((function, local))
            .or_insert_with(|| HeldViews {
                function,
                sources: Vec::new(),
                escapes: false,
            })
    }

    /// `iterable` is walked by a loop of `function`: every call whose result it
    /// can be is read across iterations, and dies with the function.
    pub(super) fn iterate_result(
        &mut self,
        callees: &CalleeReturns,
        function: FunctionId,
        iterable: &HirExpr,
    ) {
        for leaf in iterable.value_leaves_through_casts() {
            if let Some(source) = ViewSource::of_call(callees, leaf) {
                self.iterated.push((function, source));
            }
        }
    }

    /// `local` of `function` is read as something other than an array in place,
    /// so a view it holds can leave the function.
    pub(super) fn local_escapes(&mut self, function: FunctionId, local: LocalId) {
        if let Some(held) = self.held.get_mut(&(function, local)) {
            held.escapes = true;
        }
    }

    /// Every field some function returns bare.
    pub(super) fn viewed(&self) -> HashSet<FieldKey> {
        self.returned_by.values().flatten().copied().collect()
    }

    /// The fields `source` may name: what a named callee returns, or every
    /// viewed field when the callee is unnamed.
    fn keys_of(&self, source: ViewSource) -> HashSet<FieldKey> {
        match source {
            ViewSource::Callee(callee) => self
                .returned_by
                .get(&callee)
                .into_iter()
                .flatten()
                .copied()
                .collect(),
            ViewSource::Unnamed => self.viewed(),
            ViewSource::Field(key) => HashSet::from([key]),
        }
    }

    /// The viewed fields a view may outlive a rebinding of: what a kept view may
    /// name, and what a view held by a function may name when that function can
    /// store into it (or lets the view leave).
    pub(super) fn disqualified_keys(
        &self,
        writers: &FieldWriters,
        program: &HirProgram,
    ) -> HashSet<FieldKey> {
        let mut keys: HashSet<FieldKey> = self
            .kept
            .iter()
            .flat_map(|source| self.keys_of(*source))
            .collect();
        let held = self.held.values().flat_map(|views| {
            views
                .sources
                .iter()
                .map(move |source| (views.function, *source, views.escapes))
        });
        let iterated = self
            .iterated
            .iter()
            .map(|(function, source)| (*function, *source, false));
        let mut rebinders: HashMap<FieldKey, Vec<bool>> = HashMap::new();
        let releasers = writers.may_release_a_holder(program);
        for (function, source, escapes) in held.chain(iterated) {
            for key in self.keys_of(source) {
                if keys.contains(&key) {
                    continue;
                }
                let mask = rebinders
                    .entry(key)
                    .or_insert_with(|| writers.may_rebind(program, key));
                // A function the mask does not cover is a doubt.
                let may_rebind = mask.get(function.0 as usize).copied().unwrap_or(true);
                let outlives_holder = matches!(source, ViewSource::Field(_))
                    && releasers.get(function.0 as usize).copied().unwrap_or(true);
                if escapes || may_rebind || outlives_holder {
                    keys.insert(key);
                }
            }
        }
        keys
    }
}

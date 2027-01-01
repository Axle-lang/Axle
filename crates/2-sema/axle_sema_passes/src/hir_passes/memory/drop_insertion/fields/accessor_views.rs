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
//! - **Kept past the function** — a store, a retained argument, a value the callee
//!   may hand back, a launch, or a local the function reads as anything but an array
//!   in place (`raw[i]`, `raw.length`, `for (x of raw)`). The holder outlives anything
//!   this analysis follows, so the field is disqualified.
//! - **Held by a local of the function that made the call** — the view cannot
//!   outlive that function, so the field is disqualified only when the function
//!   can store into it while the local is alive ([`ViewLife::may_rebind_under`]).
//!
//! A function that returns what another one handed it is an accessor of the same field,
//! and its own callers are asked in turn. So is the function the compiler writes for
//! each trait slot:
//!
//! ```text
//!  call through the trait ──► return self.read() ──► Tank.read ──► water
//!        kept?                 the slot's function ─► Spring.read   (a new array: none)
//! ```
//!
//! A whole field read straight into a local (`let s = h.slot`) is the same
//! view without the call, and is judged the same way, with one more way to lose
//! it: the holder may be released while the local is alive
//! ([`ViewLife::may_release_a_holder_under`]).
//!
//! A view given to a call is read until the call returns, so the function it runs must not
//! store into the field. A store into the same field of **another** object loses nothing:
//! `pack(from.data, mut out)` fills `out`, and [`Loan::out_of_reach`] says `from` is not it.
//!
//! A value read from **inside** what a field holds (`let n = s.head.next`) is lost
//! with it: replacing `s.head` releases the object `n` lies in. Every field on the
//! way to a value is therefore viewed with it, whether a local, a `return` or a
//! longer-lived place keeps the value.
//!
//! Which way it errs: a kept call whose bodies are not all known (a function value, a
//! trait the program does not hold whole) may return any viewed field, so it
//! disqualifies every one; a function whose writes cannot be bounded disqualifies
//! every view it holds — a leak, never a release under a live view.
//!
//! Entry: filled while each body is walked. Exit: read once, after the last
//! body, by the solve that decides eligibility.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, TypeId};
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::HirExpr;

use axle_sema_kernel::dataflow;

use crate::hir_passes::memory::caller_reach::{FieldPart, ViewLife};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// Where a kept view comes from.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum ViewSource {
    /// The result of a call to this named function.
    Callee(FunctionId),
    /// The result of a call no body can be named for.
    Unnamed,
    /// A whole field read out of a place that outlives the statement.
    Field(FieldSlot),
    /// Something inside the object this field holds: `s.head` for `s.head.next`.
    Inside(FieldSlot),
}

impl ViewSource {
    /// What the result of a call may be a view of: one source per body the call may run.
    /// Empty for any other value, and for a result that names no storage.
    fn of_call(callees: &CalleeReturns, value: &HirExpr) -> Vec<Self> {
        let Some(result) = value.produced_by_call() else {
            return Vec::new();
        };
        if result.read_at.is_primitive_or_void() {
            return Vec::new();
        }
        match callees.every_body_run_by(&result.call.target) {
            Some(bodies) => bodies.into_iter().map(Self::Callee).collect(),
            None => vec![Self::Unnamed],
        }
    }

    /// The field this source is, when it is one.
    fn field(self) -> Option<FieldSlot> {
        match self {
            Self::Field(key) | Self::Inside(key) => Some(key),
            Self::Callee(_) | Self::Unnamed => None,
        }
    }
}

/// The views one local of a function holds.
#[derive(Default)]
struct HeldViews {
    sources: Vec<ViewSource>,
    /// The local is read as something other than an array in place.
    escapes: bool,
}

/// One view alive in a function.
#[derive(Clone, Copy)]
struct View {
    function: FunctionId,
    source: ViewSource,
    /// [`Loan::out_of_reach`], for a view a caller lends.
    out_of_reach: Option<TypeId>,
    /// The local that holds it. One a loop iterates or a caller lends has no name
    /// here, and is alive as long as the function runs.
    name: Option<LocalId>,
    /// It can leave the function.
    escapes: bool,
}

impl View {
    /// Whether what field `key` held may be released while this view is read.
    fn may_be_lost(&self, key: FieldSlot, life: &mut ViewLife) -> bool {
        if self.escapes {
            return true;
        }
        let field = FieldPart::Whole(key);
        let is_out_of_reach = |class| life.has_field(class, key);
        if self.out_of_reach.is_some_and(is_out_of_reach) {
            return life.may_run_unseen_code(self.function);
        }
        let Some(name) = self.name else {
            return life.may_rebind(self.function, field);
        };
        let read_off_a_holder = matches!(self.source, ViewSource::Field(_));
        life.may_rebind_under(self.function, name, field)
            || (read_off_a_holder && life.may_release_a_holder_under(self.function, name))
    }
}

/// What the walked bodies say about fields returned as views.
#[derive(Default)]
pub(super) struct AccessorViews {
    /// What each function hands its caller a view of, by function id.
    returned_by: HashMap<FunctionId, HashSet<ViewSource>>,
    /// The sources some holder keeps past its function.
    kept: HashSet<ViewSource>,
    /// The locals that hold a view, by `(function, local)`.
    held: HashMap<(FunctionId, LocalId), HeldViews>,
    /// The views a loop iterates.
    iterated: Vec<View>,
    /// What a caller lends to each function while it runs.
    lent: HashSet<(Loan, ViewSource)>,
}

/// A call gives a view to the function it runs, which reads it until it returns.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Loan {
    pub(super) callee: FunctionId,
    /// The class of the object the view is a field of, when nothing the call is given leads
    /// to that object ([`SeparateObjects`](crate::hir_passes::memory::caller_reach::SeparateObjects)).
    pub(super) out_of_reach: Option<TypeId>,
}

impl AccessorViews {
    /// `function` returns `value`, or something inside it: the field it reads, and what
    /// the call it comes from handed back.
    pub(super) fn record_return(
        &mut self,
        callees: &CalleeReturns,
        function: FunctionId,
        value: &HirExpr,
    ) {
        let returned = self.returned_by.entry(function).or_default();
        returned.extend(value.whole_field_key().map(ViewSource::Field));
        returned.extend(ViewSource::of_call(callees, value));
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
            .flat_map(|leaf| ViewSource::of_call(callees, leaf))
            .collect();
        if sources.is_empty() {
            return;
        }
        self.held_by(function, local).sources.extend(sources);
    }

    /// `local` of `function` is initialised from the storage `source` names.
    pub(super) fn hold_source_in_local(
        &mut self,
        function: FunctionId,
        local: LocalId,
        source: ViewSource,
    ) {
        self.held_by(function, local).sources.push(source);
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
        self.held.entry((function, local)).or_default()
    }

    /// A loop of `function` reads the storage `source` names across its iterations. The
    /// view has no name, and dies with the function.
    pub(super) fn iterate(&mut self, function: FunctionId, source: ViewSource) {
        self.iterated.push(View {
            function,
            source,
            out_of_reach: None,
            name: None,
            escapes: false,
        });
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
            for source in ViewSource::of_call(callees, leaf) {
                self.iterate(function, source);
            }
        }
    }

    /// `value` is given by `loan`, or encloses what is: the field it reads, and what the call
    /// it comes from returned, may be replaced meanwhile, as in `callee(s.head, mut s)`.
    pub(super) fn lend(&mut self, callees: &CalleeReturns, loan: Loan, value: &HirExpr) {
        let field = value.whole_field_key().map(ViewSource::Inside);
        let returned = ViewSource::of_call(callees, value);
        let sources = field.into_iter().chain(returned);
        self.lent.extend(sources.map(|source| (loan, source)));
    }

    /// `local` of `function` is read as something other than an array in place,
    /// so a view it holds can leave the function.
    pub(super) fn local_escapes(&mut self, function: FunctionId, local: LocalId) {
        if let Some(held) = self.held.get_mut(&(function, local)) {
            held.escapes = true;
        }
    }

    /// Every field some function returns.
    pub(super) fn viewed(&self) -> HashSet<FieldSlot> {
        self.keys_of([ViewSource::Unnamed])
    }

    /// The fields `sources` may name, through every function that hands on what another
    /// one returned.
    fn keys_of(&self, sources: impl IntoIterator<Item = ViewSource>) -> HashSet<FieldSlot> {
        dataflow::propagate(sources, |source| self.handed_on_by(source))
            .into_iter()
            .filter_map(ViewSource::field)
            .collect()
    }

    /// What `source` hands on: what its body returns, or for one no table names, what any
    /// body returns.
    fn handed_on_by(&self, source: ViewSource) -> Vec<ViewSource> {
        match source {
            ViewSource::Callee(callee) => {
                let returned = self.returned_by.get(&callee);
                returned.into_iter().flatten().copied().collect()
            }
            ViewSource::Unnamed => self.returned_by.values().flatten().copied().collect(),
            ViewSource::Field(_) | ViewSource::Inside(_) => Vec::new(),
        }
    }

    /// The viewed fields a view may outlive a rebinding of: what a kept view may
    /// name, and what a view held by a function may name when that function can
    /// store into it while the view is alive (or lets the view leave).
    pub(super) fn disqualified_keys(&self, mut life: ViewLife) -> HashSet<FieldSlot> {
        let mut keys = self.keys_of(self.kept.iter().copied());
        for view in self.views_within_a_function() {
            for key in self.keys_of([view.source]) {
                if !keys.contains(&key) && view.may_be_lost(key, &mut life) {
                    keys.insert(key);
                }
            }
        }
        keys
    }

    /// Every view a function holds in a local, iterates or is lent.
    fn views_within_a_function(&self) -> impl Iterator<Item = View> + '_ {
        let held = self.held.iter().flat_map(|(&(function, local), views)| {
            views.sources.iter().map(move |&source| View {
                function,
                source,
                out_of_reach: None,
                name: Some(local),
                escapes: views.escapes,
            })
        });
        let lent = self.lent.iter().map(|&(loan, source)| View {
            function: loan.callee,
            source,
            out_of_reach: loan.out_of_reach,
            name: None,
            escapes: false,
        });
        held.chain(self.iterated.iter().copied()).chain(lent)
    }
}

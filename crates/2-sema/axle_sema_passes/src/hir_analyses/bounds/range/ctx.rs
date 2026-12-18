//! The read-only context every step of the interpretation reads, and the
//! interior-mutable channels it records proofs through.
//!
//! Role: carry the facts that are fixed for one function's interpretation —
//! which locals are poisoned, what each local's declared type confines its
//! stored interval to, the widening ladder, the parameter seeds, the published
//! callee summaries — beside the three channels the fixpoint *writes* as it
//! converges.
//!
//! Entry invariant: the collectors in [`super::collect`] have run over the body.
//! Exit invariant: the interior-mutable maps hold the converged stamping
//! round's verdicts — only the `RangeMode::Stamp` round writes them, so a
//! mid-widening round never reaches them.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::HirLoopGuardRanges;

use axle_sema_facts::int::ty_range::fit_or_top;
use axle_sema_kernel::dataflow::loop_jumps::LoopJumps;

use super::callees::CalleeSummaries;
use super::env::Env;
use super::expression_facts::ExpressionFacts;
use crate::hir_analyses::nonneg_facts::{interval_proves_nonneg, SRC_RANGE};

/// Whether an evaluation round may write verdicts onto the HIR and into the
/// recording channels, or only measures intervals for the fixpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RangeMode {
    /// A dry round: intervals only, nothing recorded and nothing elided.
    Measure,
    /// The converged round over the final loop-head invariants.
    Stamp,
    /// The converged round of the window proof: the only verdict it writes is the
    /// withdrawal of a store check the interval proves, so it elides no bounds
    /// check and records no fact for a later reader.
    Window,
}

impl RangeMode {
    /// Whether this round records verdicts.
    pub(crate) fn stamps(self) -> bool {
        self == RangeMode::Stamp
    }

    /// Whether this round withdraws the store checks of bounded slots it proves.
    pub(crate) fn proves_windows(self) -> bool {
        self == RangeMode::Window
    }
}

/// Read-only per-function context: the alias-poisoned locals (always ⊤) and
/// each integer local's declared-type value range (the two's-complement wrap
/// bound `env_set` confines every stored interval to).
///
/// No element counts: the length an access is proven against is the stamped
/// `HirLenSource` on the access itself, not a table this pass keeps beside it.
pub(crate) struct RangeCtx {
    pub(super) poisoned: HashSet<LocalId>,
    pub(super) local_ranges: HashMap<LocalId, Interval>,
    /// The window of each local whose type declares one. Every store into such a
    /// local went through the window check, so a read holds it whatever the
    /// environment lost to a join or a widening. A local whose address is taken is
    /// read as ⊤ before this is asked: a store through the alias is not checked.
    pub(super) declared_windows: HashMap<LocalId, Interval>,
    pub(super) widen_thresholds: Vec<i128>,
    /// Seed intervals for this function's parameter reads, set only by the
    /// interprocedural `hir_analyses::nonneg_params` re-interpretation — the
    /// join of a parameter's proven call-site argument intervals. Empty on the
    /// intraprocedural `run` pass, where a `Param` read is ⊤. Never widened
    /// past the seed, which soundly over-approximates every value the parameter
    /// can take (all call sites are statically visible when a seed exists).
    pub(super) param_ranges: HashMap<ParamId, Interval>,
    /// The parameters the body writes or takes the address of. Their entry seed
    /// answers every read and no guard narrows them: the environment cannot
    /// follow a store that goes through the parameter or an alias of it.
    pub(super) rewritten_params: HashSet<ParamId>,
    /// The range-typed locals the body neither reassigns nor takes the address of.
    /// Such a local holds the range it was initialised with at every read, so the
    /// environment may carry the interval of each of its ends — see `held_range`.
    pub(super) held_ranges: HashSet<LocalId>,
    /// The interval every cell of a sealed array table holds, by the table's
    /// local — see `sealed_tables`. Written once, when the context is
    /// built, and lent to a hypothesis by `with_element_ranges`; a table absent
    /// from it reads as ⊤.
    pub(super) element_ranges: RefCell<HashMap<LocalId, Interval>>,
    /// Node-ids proven `>= 0` on the converged stamping pass, each keyed to
    /// its full proven [`Interval`] — drained into
    /// [`HirProgram::nonneg_values`](axle_hir::program::HirProgram::nonneg_values).
    /// Interior-mutable because `eval` records through a shared `&RangeCtx`.
    pub(super) nonneg: RefCell<HashMap<HirNodeId, Interval>>,
    /// Every `return <expr>` value's interval, recorded **unconditionally** — the
    /// raw answer, not the non-negative subset [`Self::nonneg`] keeps.
    ///
    /// The summary producer needs the interval even when it is *not* non-negative:
    /// that is what it narrows a premise candidate against. Filtered, the first
    /// round would hand back nothing to narrow with.
    pub(super) ret_ranges: RefCell<HashMap<HirNodeId, Interval>>,
    /// The operand intervals of every `while` guard the converged stamping pass
    /// reached, keyed by the guard's node — drained into
    /// [`HirProgram::loop_guard_ranges`](axle_hir::program::HirProgram::loop_guard_ranges).
    pub(super) loop_guards: RefCell<HashMap<HirNodeId, HirLoopGuardRanges>>,
    /// The conditional return summaries published so far
    /// (`HirProgram::fn_return_bounds`) and the method table that resolves a
    /// call to the function one is keyed by. Empty on the intraprocedural `run`
    /// pass, where a `Call` is ⊤.
    pub(super) callees: CalleeSummaries,
    /// The jump frames of the loop bodies (and `finally` blocks) enclosing the
    /// statement being interpreted, innermost last — see `jumps`.
    pub(super) jump_frames: RefCell<LoopJumps<Env>>,
    /// The sums and differences a comparison names, each with the environment
    /// slot that holds what the guards proved about it — see `expression_facts`.
    pub(super) expression_facts: ExpressionFacts,
}

impl RangeCtx {
    /// `true` when `id`'s address is taken somewhere in the function — a
    /// mutation channel this pass cannot follow, so the local reads as ⊤.
    pub(super) fn is_poisoned(&self, id: LocalId) -> bool {
        self.poisoned.contains(&id)
    }

    /// The declared integer-type range of `id`, or `None` for a non-integer
    /// local. `env_refine` confines every stored interval to this: an Axle
    /// integer holds a two's-complement value, so a math-interval exceeding
    /// the type is unsound as a bound and collapses to ⊤ (see `env::env_refine`).
    pub(super) fn local_range(&self, id: LocalId) -> Option<Interval> {
        self.local_ranges.get(&id).copied()
    }

    /// The window `id`'s type declares, or `None` for a local with no window.
    pub(super) fn declared_window_of(&self, id: LocalId) -> Option<Interval> {
        self.declared_windows.get(&id).copied()
    }

    /// The seeded interval of parameter `id` — the interprocedural
    /// non-negativity join set by `nonneg_params` — or ⊤ when unseeded. The
    /// intraprocedural `run` pass seeds no parameter, so every `Param` read is
    /// ⊤ there; only the `nonneg_params` re-interpretation supplies a seed, and
    /// only for a parameter proven non-negative at every visible call site.
    pub(super) fn param_range(&self, id: ParamId) -> Interval {
        self.param_ranges
            .get(&id)
            .copied()
            .unwrap_or(Interval::top())
    }

    /// `true` when the body writes `id` or takes its address.
    pub(super) fn writes_param(&self, id: ParamId) -> bool {
        self.rewritten_params.contains(&id)
    }

    /// What reading a cell of `receiver` yields: the sealed table's element
    /// interval when `receiver` is a bare local that has one and the read's own
    /// type (`ty_range`) can hold it, ⊤ otherwise.
    pub(super) fn cell_read(&self, receiver: &HirExpr, ty_range: Option<Interval>) -> Interval {
        let HirExprKind::Local(id) = receiver.kind else {
            return Interval::top();
        };
        let cells = self.element_ranges.borrow().get(&id).copied();
        fit_or_top(cells.unwrap_or(Interval::top()), ty_range)
    }

    /// What reading `field` yields: the window its slot declares, or ⊤ for a slot
    /// with none or a window the read's own type (`ty_range`) cannot hold.
    ///
    /// A window belongs to the slot, never to the value: the read's type is
    /// peeled, so the declaration is the only place it can come from. The premise
    /// is a bounded local's — every store into the slot passed the store check —
    /// and it holds whatever the receiver is, because the window is the type's,
    /// not the object's. A window excluding `0` is no premise: a field starts
    /// zero-filled, an implicit store that passes no check, so the table never
    /// records one.
    pub(super) fn field_read(&self, field: &HirFieldExpr, ty_range: Option<Interval>) -> Interval {
        match self.callees.field_window(field.origin, field.index) {
            Some(window) => fit_or_top(window, ty_range),
            None => Interval::top(),
        }
    }

    /// Runs `read` on this context as if `ranges` were the sealed-table
    /// intervals, then puts the real ones back.
    pub(super) fn with_element_ranges<R>(
        &self,
        ranges: HashMap<LocalId, Interval>,
        read: impl FnOnce(&Self) -> R,
    ) -> R {
        let real = self.element_ranges.replace(ranges);
        let answer = read(self);
        self.element_ranges.replace(real);
        answer
    }

    /// The loop-widening threshold ladder for this function: the `C-1` /
    /// `-(C-1)` bounds of every `% C` and the `mask` of every `& mask` in the
    /// body. Widening a moving endpoint snaps to the tightest of these instead
    /// of jumping to ∓∞, so a bound a modulus re-establishes each iteration
    /// (the LCG `seed = (seed*A) % M` staying `<= M-1`) survives the fixpoint.
    pub(super) fn widen_thresholds(&self) -> &[i128] {
        &self.widen_thresholds
    }

    /// Record that the expression `id` is provably `>= 0`, with its full
    /// proven `interval` (the tightest bound reaches `codegen`, not just the
    /// sign). Called from `eval` only on the converged stamping pass, at the
    /// positions a consumer reads: a `Call` argument, a `Div`/`Mod` operand, an
    /// element count, an index and a range bound.
    pub(super) fn mark_nonneg(&self, id: HirNodeId, interval: Interval) {
        if !id.names_one_node() {
            return;
        }
        self.nonneg.borrow_mut().insert(id, interval);
    }

    /// Record `interval` for the operand `id` of a position a consumer reads —
    /// an index, a range bound — when it **proves** `>= 0`, and nothing when it
    /// does not: an absent entry is the conservative answer, a ⊤ or ⊥ entry would
    /// read as a proof. Called from `eval` only on the converged stamping pass.
    pub(super) fn mark_operand_if_nonneg(&self, id: HirNodeId, interval: Interval) {
        if interval_proves_nonneg(interval, SRC_RANGE) {
            self.mark_nonneg(id, interval);
        }
    }

    /// Record a `return` value's interval, whatever it is — see
    /// [`Self::ret_ranges`].
    pub(super) fn mark_return(&self, id: HirNodeId, interval: Interval) {
        if !id.names_one_node() {
            return;
        }
        self.ret_ranges.borrow_mut().insert(id, interval);
    }

    /// Record the operand intervals of the `while` guard `id`, joined with any
    /// the same guard already filed in this interpretation — a body replayed
    /// under another state answers for both.
    pub(super) fn mark_loop_guard(&self, id: HirNodeId, ranges: HirLoopGuardRanges) {
        if !id.names_one_node() {
            return;
        }
        let mut filed = self.loop_guards.borrow_mut();
        let merged = match filed.get(&id) {
            Some(earlier) => earlier.join(ranges),
            None => ranges,
        };
        filed.insert(id, merged);
    }

    /// The one `#[cfg(test)]` constructor: an all-empty context over `poisoned`.
    /// A test that needs one of the other fields sets it directly through the
    /// struct-update syntax — the fields are `pub(super)`, so a descendant of
    /// `range` fills them without a constructor per field:
    /// `RangeCtx { local_ranges: …, ..RangeCtx::for_test(HashSet::new()) }`.
    ///
    /// No local-type ranges, thresholds, parameter seeds or sealed-table
    /// elements are seedable here: the store-clamp and threshold paths are
    /// covered end-to-end through `run` via `func_with_locals`, and this context
    /// is for exercising the interval-domain transfer functions on their own
    /// frontier.
    #[cfg(test)]
    pub(crate) fn for_test(poisoned: HashSet<LocalId>) -> Self {
        Self {
            poisoned,
            local_ranges: HashMap::new(),
            declared_windows: HashMap::new(),
            widen_thresholds: Vec::new(),
            param_ranges: HashMap::new(),
            rewritten_params: HashSet::new(),
            held_ranges: HashSet::new(),
            element_ranges: RefCell::new(HashMap::new()),
            nonneg: RefCell::new(HashMap::new()),
            ret_ranges: RefCell::new(HashMap::new()),
            loop_guards: RefCell::new(HashMap::new()),
            callees: CalleeSummaries::default(),
            jump_frames: RefCell::default(),
            expression_facts: ExpressionFacts::default(),
        }
    }
}

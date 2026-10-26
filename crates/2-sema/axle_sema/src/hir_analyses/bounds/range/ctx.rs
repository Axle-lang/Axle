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
//! round's verdicts — only the `RangeMode::Stamp` round writes, so a mid-widening
//! round never reaches them.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use axle_hir::{HirExpr, HirExprKind, HirLoopGuardRanges, HirNodeId, LocalId, ParamId};

use axle_hir_facts::int::ty_range::fit_or_top;
use axle_sema_kernel::interval::Interval;

use super::callees::CalleeSummaries;
use super::jumps::PendingJumps;

/// Whether an evaluation round may write verdicts onto the HIR and into the
/// recording channels, or only measures intervals for the fixpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RangeMode {
    /// A dry round: intervals only, nothing recorded and nothing elided.
    Measure,
    /// The converged round over the final loop-head invariants.
    Stamp,
}

impl RangeMode {
    /// Whether this round records verdicts.
    pub(crate) fn stamps(self) -> bool {
        self == RangeMode::Stamp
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
    pub(super) widen_thresholds: Vec<i128>,
    /// Seed intervals for this function's parameter reads, set only by the
    /// interprocedural `hir_analyses::nonneg_params` re-interpretation — the
    /// join of a parameter's proven call-site argument intervals. Empty on the
    /// intraprocedural `run` pass, where a `Param` read is ⊤. Never widened
    /// past the seed, which soundly over-approximates every value the parameter
    /// can take (all call sites are statically visible when a seed exists).
    pub(super) param_ranges: HashMap<ParamId, Interval>,
    /// The interval every cell of a sealed array table holds, by the table's
    /// local — see `sealed_tables`. Written once, when the context is
    /// built, and lent to a hypothesis by `with_element_ranges`; a table absent
    /// from it reads as ⊤.
    pub(super) element_ranges: RefCell<HashMap<LocalId, Interval>>,
    /// Node-ids proven `>= 0` on the converged stamping pass, each keyed to
    /// its full proven [`Interval`] — drained into
    /// [`HirProgram::nonneg_values`](axle_hir::HirProgram::nonneg_values).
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
    /// [`HirProgram::loop_guard_ranges`](axle_hir::HirProgram::loop_guard_ranges).
    pub(super) loop_guards: RefCell<HashMap<HirNodeId, HirLoopGuardRanges>>,
    /// The conditional return summaries published so far
    /// (`HirProgram::fn_return_bounds`) and the method table that resolves a
    /// call to the function one is keyed by. Empty on the intraprocedural `run`
    /// pass, where a `Call` is ⊤.
    pub(super) callees: CalleeSummaries,
    /// The jump frames of the loop bodies (and `finally` blocks) enclosing the
    /// statement being interpreted, innermost last — see `jumps`.
    pub(super) jump_frames: RefCell<Vec<PendingJumps>>,
}

impl RangeCtx {
    /// `true` when `id`'s address is taken somewhere in the function — a
    /// mutation channel this pass cannot follow, so the local reads as ⊤.
    pub(super) fn is_poisoned(&self, id: LocalId) -> bool {
        self.poisoned.contains(&id)
    }

    /// The declared integer-type range of `id`, or `None` for a non-integer
    /// local. `env_set` confines every stored interval to this: an Axle
    /// integer holds a two's-complement value, so a math-interval exceeding
    /// the type is unsound as a bound and collapses to ⊤ (see `env::env_set`).
    pub(super) fn local_range(&self, id: LocalId) -> Option<Interval> {
        self.local_ranges.get(&id).copied()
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
    /// two positions codegen reads (a `Call` argument, a `Div`/`Mod`
    /// operand) and at the operand of an integer-to-float cast proven `>= 1`,
    /// which `float_divisor` reads.
    pub(super) fn mark_nonneg(&self, id: HirNodeId, interval: Interval) {
        if !id.is_table_keyable() {
            return;
        }
        self.nonneg.borrow_mut().insert(id, interval);
    }

    /// Record a `return` value's interval, whatever it is — see
    /// [`Self::ret_ranges`].
    pub(super) fn mark_return(&self, id: HirNodeId, interval: Interval) {
        if !id.is_table_keyable() {
            return;
        }
        self.ret_ranges.borrow_mut().insert(id, interval);
    }

    /// Record the operand intervals of the `while` guard `id`, joined with any
    /// the same guard already filed in this interpretation — a body replayed
    /// under another state answers for both.
    pub(super) fn mark_loop_guard(&self, id: HirNodeId, ranges: HirLoopGuardRanges) {
        if !id.is_table_keyable() {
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
            widen_thresholds: Vec::new(),
            param_ranges: HashMap::new(),
            element_ranges: RefCell::new(HashMap::new()),
            nonneg: RefCell::new(HashMap::new()),
            ret_ranges: RefCell::new(HashMap::new()),
            loop_guards: RefCell::new(HashMap::new()),
            callees: CalleeSummaries::default(),
            jump_frames: RefCell::new(Vec::new()),
        }
    }
}

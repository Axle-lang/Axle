//! Value-range analysis — stamp `BoundsCheckPolicy::Elided` on every array
//! index proven within `[0, N)` of a static-length receiver.
//!
//! # Pipeline role
//!
//! A read-only analysis (runs after `index_signedness` / `div_guard`): it
//! forward-propagates a per-function abstract environment (`LocalId →
//! Interval`, over `axle_sema_kernel::interval`) through each user
//! function body and, at every `arr[idx]` site whose receiver has a
//! compile-time length `N`, elides the runtime bounds guard when the
//! index interval provably fits `[0, N)`. Codegen then drops the
//! `icmp uge idx, N → axle_panic_oob` and emits the bare `inbounds` GEP.
//!
//! # Soundness (paramount)
//!
//! A wrongly-elided check is a memory-safety hole, so the analysis is
//! conservative by construction:
//!   * The default everywhere is ⊤ (unknown): an unmodelled expression, an
//!     untracked or alias-poisoned local, or a loop that fails to converge
//!     yields ⊤, which never fits any length — the check stays `Checked`.
//!   * A local whose address is taken is poisoned (a store through the
//!     alias is invisible to this value-blind pass), mirroring `div_guard`
//!     / `index_signedness`.
//!   * The length `N` is the stamped `HirLenSource::Const(n)` — the field
//!     codegen dispatches its own guard on — so proving `idx < N` bounds the
//!     very allocation the `inbounds` GEP is built against.
//!   * Only a constant length is handled. A `Header` length is a runtime
//!     value this engine has no numeral for, and an `Unknown` one is no
//!     length at all; both are left `Checked`.
//!
//! The pass only ever writes `Elided`, never `Checked`, so it can tighten
//! a guard away but never re-introduce one — an index already proven at
//! lowering is untouched, and an un-run pass leaves every guard in place
//! (correct, just unoptimised).

mod carry;
mod env;
mod eval;
mod eval_pure;
mod interp;
mod place;

use axle_hir::query::return_sites::return_value_nodes;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    ArithOp, BitOp, FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction,
    HirNodeId, HirProgram, HirReturnBound, LocalId, ParamId,
};
use axle_hir_facts::int::ty_range::int_type_range;
use axle_sema_kernel::interval::{Interval, NEG_INF, POS_INF};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Read-only per-function context: the alias-poisoned locals (always ⊤) and
/// each integer local's declared-type value range (the two's-complement wrap
/// bound `env_set` confines every stored interval to).
///
/// No element counts: the length an access is proven against is the stamped
/// `HirLenSource` on the access itself, not a table this pass keeps beside it.
pub(crate) struct RangeCtx {
    poisoned: HashSet<LocalId>,
    local_ranges: HashMap<LocalId, Interval>,
    widen_thresholds: Vec<i128>,
    /// Seed intervals for this function's parameter reads, set only by the
    /// interprocedural `hir_analyses::nonneg_params` re-interpretation — the
    /// join of a parameter's proven call-site argument intervals. Empty on the
    /// intraprocedural `run` pass, where a `Param` read is ⊤. Never widened
    /// past the seed, which soundly over-approximates every value the parameter
    /// can take (all call sites are statically visible when a seed exists).
    param_ranges: HashMap<ParamId, Interval>,
    /// Node-ids proven `>= 0` on the converged stamping pass, each keyed to
    /// its full proven [`Interval`] — drained into
    /// [`HirProgram::nonneg_values`]. Interior-mutable because `eval` records
    /// through a shared `&RangeCtx`; only the `stamp == true` pass writes, so
    /// the map reflects the fixpoint's converged invariant, never a
    /// mid-widening round.
    nonneg: RefCell<HashMap<HirNodeId, Interval>>,
    /// Every `return <expr>` value's interval, recorded **unconditionally** — the
    /// raw answer, not the non-negative subset [`Self::nonneg`] keeps.
    ///
    /// The summary producer needs the interval even when it is *not* non-negative:
    /// that is what it narrows a premise candidate against. Filtered, the first
    /// round would hand back nothing to narrow with.
    ret_ranges: RefCell<HashMap<HirNodeId, Interval>>,
    /// The conditional return summaries published so far
    /// ([`HirProgram::fn_return_bounds`]). Empty on the intraprocedural `run`
    /// pass, where a `Call` is ⊤.
    fn_returns: HashMap<FunctionId, HirReturnBound>,
}

impl RangeCtx {
    /// `true` when `id`'s address is taken somewhere in the function — a
    /// mutation channel this pass cannot follow, so the local reads as ⊤.
    fn is_poisoned(&self, id: LocalId) -> bool {
        self.poisoned.contains(&id)
    }

    /// The declared integer-type range of `id`, or `None` for a non-integer
    /// local. `env_set` confines every stored interval to this: an Axle
    /// integer holds a two's-complement value, so a math-interval exceeding
    /// the type is unsound as a bound and collapses to ⊤ (see `env::env_set`).
    fn local_range(&self, id: LocalId) -> Option<Interval> {
        self.local_ranges.get(&id).copied()
    }

    /// The seeded interval of parameter `id` — the interprocedural
    /// non-negativity join set by `nonneg_params` — or ⊤ when unseeded. The
    /// intraprocedural `run` pass seeds no parameter, so every `Param` read is
    /// ⊤ there (its historical value); only the `nonneg_params`
    /// re-interpretation supplies a seed, and only for a parameter proven
    /// non-negative at every visible call site.
    /// What a call to `id` returns, given that every integer argument at the site
    /// sits inside the summary's premise — ⊤ when no summary is published, or when
    /// the arguments do not establish the premise.
    ///
    /// The premise is checked *here*, against the intervals the site actually
    /// proved, so a summary can never be read under weaker assumptions than the
    /// ones it was derived under.
    fn return_range(&self, id: FunctionId, int_args: &[Interval]) -> Interval {
        let Some(bound) = self.fn_returns.get(&id).copied() else {
            return Interval::top();
        };
        if int_args.iter().all(|iv| iv.le(bound.premise)) {
            bound.result
        } else {
            Interval::top()
        }
    }

    fn param_range(&self, id: ParamId) -> Interval {
        self.param_ranges
            .get(&id)
            .copied()
            .unwrap_or(Interval::top())
    }

    /// The loop-widening threshold ladder for this function: the `C-1` /
    /// `-(C-1)` bounds of every `% C` and the `mask` of every `& mask` in the
    /// body. Widening a moving endpoint snaps to the tightest of these instead
    /// of jumping to ∓∞, so a bound a modulus re-establishes each iteration
    /// (the LCG `seed = (seed*A) % M` staying `<= M-1`) survives the fixpoint.
    fn widen_thresholds(&self) -> &[i128] {
        &self.widen_thresholds
    }

    /// Record that the expression `id` is provably `>= 0`, with its full
    /// proven `interval` (the tightest bound reaches `codegen`, not just the
    /// sign). Called from `eval` only on the converged stamping pass, at the
    /// two positions codegen reads (a `Call` argument, a `Div`/`Mod`
    /// operand).
    pub(super) fn mark_nonneg(&self, id: HirNodeId, interval: Interval) {
        if is_unkeyable(id) {
            return;
        }
        self.nonneg.borrow_mut().insert(id, interval);
    }

    /// Record a `return` value's interval, whatever it is — see
    /// [`Self::ret_ranges`].
    pub(super) fn mark_return(&self, id: HirNodeId, interval: Interval) {
        if is_unkeyable(id) {
            return;
        }
        self.ret_ranges.borrow_mut().insert(id, interval);
    }

    /// Test-only constructor from a raw poison set, with no local-type ranges
    /// (stores are left unclamped — the interval-domain unit tests exercise the
    /// transfer functions directly; the store-clamp and threshold paths are
    /// covered end-to-end through `run` via `func_with_locals`).
    #[cfg(test)]
    pub(crate) fn for_test(poisoned: HashSet<LocalId>) -> Self {
        Self {
            poisoned,
            local_ranges: HashMap::new(),
            widen_thresholds: Vec::new(),
            param_ranges: HashMap::new(),
            nonneg: RefCell::new(HashMap::new()),
            ret_ranges: RefCell::new(HashMap::new()),
            fn_returns: HashMap::new(),
        }
    }

    /// Test-only constructor carrying declared per-local type ranges — the
    /// input `env_set`'s two's-complement store clamp reads. Lets the clamp be
    /// exercised on its own frontier (an interval that exactly fits its width
    /// vs one value past it) rather than only end-to-end through a loop
    /// fixpoint.
    #[cfg(test)]
    pub(crate) fn for_test_with_ranges(local_ranges: HashMap<LocalId, Interval>) -> Self {
        Self {
            poisoned: HashSet::new(),
            local_ranges,
            widen_thresholds: Vec::new(),
            param_ranges: HashMap::new(),
            nonneg: RefCell::new(HashMap::new()),
            ret_ranges: RefCell::new(HashMap::new()),
            fn_returns: HashMap::new(),
        }
    }
}

/// `true` for the one id that must never become a table key.
///
/// [`HirNodeId::SYNTHETIC`] is what a node built outside lowering carries, and
/// its own doc states the consequence: entering it into an id-keyed table hands
/// that fact to every other synthetic node at once. The union in [`run`] is
/// correct because "no id repeats across functions" — true of every *minted*
/// id, and false of this one, which every unminted node shares. A wrong
/// interval under that key is not a lost elision: codegen reads it to drop a
/// bounds check, so the mark would remove a guard on a node nothing proved.
///
/// Refused at the recorder rather than asserted, and the direction is the
/// deliberate one — a dropped mark costs an elision, a kept one costs the
/// guard that elision removes.
fn is_unkeyable(id: HirNodeId) -> bool {
    id == HirNodeId::SYNTHETIC
}

/// Entry point — stamp `BoundsCheckPolicy::Elided` on every provably
/// in-bounds index across the program's user functions. Skips native /
/// async / carried-template bodies (mirrors `div_guard`): async frames are
/// rewritten before this phase, and native / carried bodies carry no
/// user-authored index loops to optimise.
pub(crate) fn run(program: &mut HirProgram) {
    // Node-ids proven `>= 0`, each with its full interval, accumulated across
    // functions then assigned to `program.nonneg_values` after the
    // mutable-borrow loop closes. A flat union is correct because a *minted*
    // node-id is program-globally unique and never re-issued, so no key
    // repeats across functions — `is_unkeyable` is what keeps the one id
    // outside that space from being a key at all.
    let mut nonneg_all: HashMap<HirNodeId, Interval> = HashMap::new();
    for f in program.iter_user_functions_mut() {
        if f.is_async || f.carried_body {
            continue;
        }
        // The intraprocedural pass seeds no parameter: a `Param` read is ⊤,
        // so nothing is proven from a parameter's value. `nonneg_params`
        // supplies the interprocedural seeds in a later re-interpretation.
        nonneg_all.extend(interpret_function(f, HashMap::new(), HashMap::new()).nonneg);
    }
    program.nonneg_values = nonneg_all;
}

/// Re-interpret a single stamped function with `param_seeds` initialising its
/// parameter reads, returning the additional non-negativity marks its body
/// proves. Skips the bodies [`run`] skips (async frame / carried generic body):
/// an async frame is a coroutine machine whose parameter is the frame pointer,
/// and a carried body already froze its decisions at stdlib-build time.
///
/// The carried-body half of that skip costs no elision: what a re-interpretation
/// would prove on a stdlib generic — a masked index, a width-derived length —
/// the lowering-time mask inference and the const-propagated widths already
/// prove before this pass sees the body. So the skip keeps the frozen decisions
/// frozen without giving anything up.
///
/// Called by [`crate::hir_analyses::nonneg_params`] once the interprocedural
/// seed of a fully-visible free function is known; the caller unions the marks
/// into [`HirProgram::nonneg_values`].
pub(crate) fn interpret_with_param_seeds(
    f: &mut HirFunction,
    param_seeds: HashMap<ParamId, Interval>,
    fn_returns: &HashMap<FunctionId, HirReturnBound>,
) -> RangeMarks {
    if f.is_async || f.carried_body {
        return RangeMarks::default();
    }
    interpret_function(f, param_seeds, fn_returns.clone())
}

/// Interpret one function body to the range fixpoint under `param_ranges`
/// (empty for the intraprocedural pass), stamping `BoundsCheckPolicy::Elided`
/// on its provably-in-bounds indices and returning the `HirNodeId → Interval`
/// non-negativity marks recorded at the positions codegen reads (a `Call`
/// argument, a `Div` / `Mod` operand).
fn interpret_function(
    f: &mut HirFunction,
    param_ranges: HashMap<ParamId, Interval>,
    fn_returns: HashMap<FunctionId, HirReturnBound>,
) -> RangeMarks {
    let local_ranges: HashMap<LocalId, Interval> = f
        .locals
        .iter()
        .filter_map(|l| int_type_range(&l.ty).map(|iv| (l.id, iv)))
        .collect();
    let poisoned = collect_poisoned(&f.body);
    let widen_thresholds = collect_widen_thresholds(&f.body, &fn_returns);
    let ctx = RangeCtx {
        poisoned,
        local_ranges,
        widen_thresholds,
        param_ranges,
        nonneg: RefCell::new(HashMap::new()),
        ret_ranges: RefCell::new(HashMap::new()),
        fn_returns,
    };
    // The **function-body** entry point, not `exec_block`: a body's trailing
    // expression is a return value and has to be recorded as one, and only a
    // caller holding the `HirFunction` can tell it apart from a nested block's
    // value.
    let _ = interp::exec_function_body(&ctx, f, env::Env::new(), true);
    let marks = RangeMarks {
        nonneg: ctx.nonneg.into_inner(),
        returns: ctx.ret_ranges.into_inner(),
    };
    debug_assert!(
        marks
            .returns
            .keys()
            .all(|id| return_value_nodes(f).contains(id)),
        "every recorded return interval must belong to a node \
         `query::return_sites` enumerates — the summary producer reads the list, \
         so a node recorded outside it is one the producer will never join over"
    );
    marks
}

/// What one body's interpretation recorded.
#[derive(Default)]
pub(crate) struct RangeMarks {
    /// Node-ids proven `>= 0`, keyed to the full proven interval — what
    /// [`HirProgram::nonneg_values`] is built from.
    pub(crate) nonneg: HashMap<HirNodeId, Interval>,
    /// Every `return` value's interval, unfiltered — read only by the summary
    /// producer in `hir_analyses::nonneg_params`.
    pub(crate) returns: HashMap<HirNodeId, Interval>,
}

/// The modulo-derived widening thresholds of `body`, largest first.
///
/// A `x % C` in the body says the value it produces has magnitude below `|C|`, and
/// the ladder already carries `|C| - 1` so the loop fixpoint stops there instead of
/// widening to ⊤. The summary producer reads the same ladder for a different
/// purpose: it needs *candidate premises*, and the modulus a body confines itself
/// by is the one interval worth assuming about its input.
pub(crate) fn modulus_ceilings(body: &HirBlock) -> Vec<i128> {
    let mut out: Vec<i128> = collect_widen_thresholds(body, &HashMap::new())
        .into_iter()
        .filter(|t| *t > 0)
        .collect();
    out.sort_unstable_by(|a, b| b.cmp(a));
    out
}

/// The set of locals whose address is taken anywhere in `body`. A `&local`
/// opens a store channel the value-blind analysis cannot track, so the
/// local is demoted to ⊤ for the whole function.
fn collect_poisoned(body: &HirBlock) -> HashSet<LocalId> {
    let mut collector = PoisonCollector {
        poisoned: HashSet::new(),
    };
    collector.visit_block(body);
    collector.poisoned
}

struct PoisonCollector {
    poisoned: HashSet<LocalId>,
}

impl HirVisit for PoisonCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            if let HirExprKind::Local(id) = &inner.kind {
                self.poisoned.insert(*id);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The loop-widening threshold ladder for `body`: for every `x % C` with a
/// literal `C`, the bounds `C-1` and `-(C-1)` a signed remainder cannot
/// exceed; for every `x & mask` with a literal non-negative `mask`, the bound
/// `mask`. These are the values a modulus / mask pins an assigned variable to
/// each iteration, so snapping the widening to them (rather than ∓∞) keeps the
/// bound alive through the fixpoint. Sound regardless of what is collected —
/// thresholds only make widening *tighter*, never wider.
fn collect_widen_thresholds(
    body: &HirBlock,
    fn_returns: &HashMap<FunctionId, HirReturnBound>,
) -> Vec<i128> {
    let mut c = ThresholdCollector {
        thresholds: Vec::new(),
        fn_returns,
    };
    c.visit_block(body);
    c.thresholds.sort_unstable();
    c.thresholds.dedup();
    c.thresholds
}

struct ThresholdCollector<'a> {
    thresholds: Vec<i128>,
    /// The published return summaries, so a **callee's** confinement reaches this
    /// body's ladder.
    ///
    /// Without it a caller widens straight past the premise it had just
    /// established. `drive`'s `s = mix(s, …)` enters the loop inside `mix`'s
    /// premise, the call returns inside it, and the join is still inside it — but
    /// `drive`'s own body carries no modulus, so the widening has no rung to stop
    /// on and sends the bound to ⊤. The next round's argument then fails the
    /// premise, the summary is refused, and the fact is lost for good. The modulus
    /// that confines the value lives in the callee; the loop that carries it lives
    /// in the caller; the ladder has to span both.
    fn_returns: &'a HashMap<FunctionId, HirReturnBound>,
}

impl HirVisit for ThresholdCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::ArithBinary(b)
                if matches!(b.op, ArithOp::Mod) && b.rhs.as_int_literal().is_some() =>
            {
                if let Some(c) = b.rhs.as_int_literal() {
                    let m = c.abs().saturating_sub(1);
                    self.thresholds.push(m);
                    self.thresholds.push(-m);
                }
            }
            // A summarised callee confines its result: stopping the widening at
            // that ceiling is what keeps the premise satisfiable across the
            // back edge.
            HirExprKind::Call(c) => {
                if let HirCallTarget::Function(fid) = &c.target {
                    if let Some(b) = self.fn_returns.get(fid) {
                        for iv in [b.premise, b.result] {
                            if let Interval::Range { lo, hi } = iv {
                                if hi < POS_INF {
                                    self.thresholds.push(hi);
                                }
                                if lo > NEG_INF {
                                    self.thresholds.push(lo);
                                }
                            }
                        }
                    }
                }
            }
            HirExprKind::BitBinary(b) if matches!(b.op, BitOp::And) => {
                for side in [&b.lhs, &b.rhs] {
                    if let Some(m) = side.as_int_literal() {
                        if m >= 0 {
                            self.thresholds.push(m);
                        }
                    }
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, ArraySize, BoundsCheckPolicy, HirArithBinary, HirAssignExpr, HirBlock, HirExpr,
        HirExprKind, HirForOfStmt, HirForPattern, HirFunction, HirIndexExpr, HirLoopMeta,
        HirNodeId, HirRangeBinary, HirStmt, HirStmtKind, HirType, HirVariableDecl, HirWhileStmt,
        IndexSignedness, RangeSignedness, ScalarSignedness,
    };

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn int_lit(n: i128) -> HirExpr {
        node(HirType::I64, HirExprKind::IntLiteral(n))
    }

    fn arr_static(n: u64) -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(n),
        }
    }

    /// A `receiver[idx]` read whose receiver is a static array of length `n`,
    /// carrying the `Const(n)` stamp lowering gives such a receiver — the pass
    /// reads the stamp, so a fixture without one tests a shape sema never
    /// produces.
    fn index_read(n: u64, receiver_local: u32, idx: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(node(
                    arr_static(n),
                    HirExprKind::Local(LocalId::new(receiver_local)),
                )),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::Signed,
                check: BoundsCheckPolicy::Checked,
                len_source: axle_hir::HirLenSource::Const(n),
            }),
        )
    }

    fn var_decl(local: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: format!("v{local}"),
                ty: HirType::I32,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn local_read(id: u32) -> HirExpr {
        node(HirType::I64, HirExprKind::Local(LocalId::new(id)))
    }

    /// `i32`-typed variants — the width where two's-complement overflow bites
    /// the value-range analysis (the bug-hunter scenarios).
    fn arith_i32(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn int_lit_i32(n: i128) -> HirExpr {
        node(HirType::I32, HirExprKind::IntLiteral(n))
    }

    fn local_read_i32(id: u32) -> HirExpr {
        node(HirType::I32, HirExprKind::Local(LocalId::new(id)))
    }

    fn func(body: HirBlock) -> HirFunction {
        HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    /// A one-function program whose locals are registered with the given
    /// `(id, ty)` pairs — needed so `env_set` sees each local's declared width
    /// and applies the two's-complement store clamp.
    fn func_with_locals(body: HirBlock, locals: &[(u32, HirType)]) -> HirFunction {
        let locals = locals
            .iter()
            .map(|(id, ty)| axle_hir::HirLocal {
                id: LocalId::new(*id),
                ty: ty.clone(),
                ..Default::default()
            })
            .collect();
        HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body,
            span: Span::dummy(),
            locals,
            ..Default::default()
        }
    }

    /// Run the analysis on a one-function program and collect every
    /// `HirExprKind::Index` node's stamped bounds policy.
    fn run_and_collect(f: HirFunction) -> Vec<BoundsCheckPolicy> {
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        collect_checks(&p.functions[0].body)
    }

    fn collect_checks(body: &HirBlock) -> Vec<BoundsCheckPolicy> {
        struct C(Vec<BoundsCheckPolicy>);
        impl HirVisit for C {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Index(i) = &e.kind {
                    self.0.push(i.check);
                }
                walk_hir_expr(self, e);
            }
        }
        let mut c = C(Vec::new());
        c.visit_block(body);
        c.0
    }

    #[test]
    fn test_run_forof_zero_to_n_index_into_static_array_is_elided() {
        // for (i of 0..8) { let x = arr[i]; }  with arr : i32[8]
        // → i ∈ [0,7] ⊂ [0,8) → the bounds check is elided.
        let idx = local_read(0);
        let body_stmt = var_decl(2, index_read(8, 1, idx));
        let range = node(
            HirType::Range(Box::new(HirType::I64)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo: Box::new(int_lit(0)),
                hi: Box::new(int_lit(8)),
                signedness: RangeSignedness::MixedSigned,
            }),
        );
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: range,
                body: HirBlock::new(vec![body_stmt], Span::dummy()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let checks = run_and_collect(func(HirBlock::new(vec![for_of], Span::dummy())));
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }

    /// The two positions that carry a `ProvenRange` must agree with the
    /// recording map, node for node: the interval on the operand slot is the
    /// one keyed by that operand's id, and nothing else is claimed.
    #[test]
    fn test_run_div_operand_ranges_agree_with_the_recorded_intervals() {
        // `12 / 4` — distinct ids on the two operands, so a writer that put
        // one operand's interval in the other's slot fails here.
        let div = div_at(
            10,
            node_at(11, HirExprKind::IntLiteral(12)),
            node_at(12, HirExprKind::IntLiteral(4)),
        );
        let mut p = HirProgram::new();
        p.push_function(func(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(div), Span::dummy())],
            Span::dummy(),
        )));
        run(&mut p);
        let (lhs, rhs, lhs_id, rhs_id) = first_div_ranges(&p);
        assert_eq!(
            lhs.interval(),
            p.nonneg_values.get(&lhs_id).copied(),
            "the dividend slot and its recorded interval disagree"
        );
        assert_eq!(
            rhs.interval(),
            p.nonneg_values.get(&rhs_id).copied(),
            "the divisor slot and its recorded interval disagree"
        );
        assert!(
            rhs.interval().is_some_and(|iv| iv.is_positive()),
            "a literal `4` divisor is bounded below by one"
        );
    }

    /// An operand the interpreter cannot bound leaves both slots at the
    /// default that claims nothing — the same silence the recording map keeps.
    /// A false bound here licenses arbitrary miscompilation downstream.
    #[test]
    fn test_run_unbounded_div_operand_keeps_the_no_claim_default() {
        // `p / 4` with `p` a parameter — ⊤, so nothing is proven about either
        // operand and neither slot may claim anything.
        let div = div_at(
            10,
            node_at(11, HirExprKind::Param(axle_hir::ParamId::new(0))),
            node_at(12, HirExprKind::IntLiteral(4)),
        );
        let mut p = HirProgram::new();
        p.push_function(func(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(div), Span::dummy())],
            Span::dummy(),
        )));
        run(&mut p);
        assert!(p.nonneg_values.is_empty());
        let (lhs, rhs, _, _) = first_div_ranges(&p);
        assert_eq!(*lhs, axle_hir::ProvenRange::Unknown);
        assert_eq!(*rhs, axle_hir::ProvenRange::Unknown);
    }

    /// The other carrying position: a call's argument slots must be positional
    /// and agree, entry by entry, with the recording map. A non-integer or
    /// unbounded argument holds a slot that claims nothing rather than shifting
    /// its neighbour's bound into it.
    #[test]
    fn test_run_call_argument_ranges_agree_with_the_recorded_intervals() {
        let call = HirExpr::new(
            HirNodeId::new(10),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: axle_hir::HirCallTarget::Function(axle_hir::FunctionId::new(0)),
                args: vec![
                    node_at(11, HirExprKind::Param(axle_hir::ParamId::new(0))),
                    node_at(12, HirExprKind::IntLiteral(7)),
                ],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let mut p = HirProgram::new();
        p.push_function(func(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), Span::dummy())],
            Span::dummy(),
        )));
        run(&mut p);
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("the fixture expression is a call");
        };
        for (k, arg) in c.args.iter().enumerate() {
            assert_eq!(
                c.effect.arg_range(k).interval(),
                p.nonneg_values.get(&arg.id).copied(),
                "argument {k} and its recorded interval disagree"
            );
        }
        assert_eq!(c.effect.arg_range(0), axle_hir::ProvenRange::Unknown);
        assert_eq!(
            c.effect.arg_range(1),
            axle_hir::ProvenRange::Proven(Interval::constant(7))
        );
    }

    /// An `i64` expression node with an explicit id.
    fn node_at(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I64, kind)
    }

    /// `lhs / rhs` at node `id`.
    fn div_at(id: u32, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Div,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    /// The first `Div` / `Mod`'s two operand ranges, with the node ids the
    /// recording map keys them by.
    fn first_div_ranges(
        p: &HirProgram,
    ) -> (
        axle_hir::Stamped<axle_hir::ProvenRange>,
        axle_hir::Stamped<axle_hir::ProvenRange>,
        HirNodeId,
        HirNodeId,
    ) {
        struct C(Option<(axle_hir::DivFacts, HirNodeId, HirNodeId)>);
        impl HirVisit for C {
            fn visit_expr(&mut self, e: &HirExpr) {
                if self.0.is_none() {
                    if let HirExprKind::ArithBinary(a) = &e.kind {
                        if matches!(a.op, ArithOp::Div | ArithOp::Mod) {
                            self.0 = Some((a.div_facts(), a.lhs.id, a.rhs.id));
                        }
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut c = C(None);
        c.visit_block(&p.functions[0].body);
        let (facts, l, r) = c.0.expect("the fixture body holds a division");
        (facts.lhs_range, facts.rhs_range, l, r)
    }

    #[test]
    fn test_run_unknown_index_stays_checked() {
        // let x = arr[p];  with an unproven index (Param) → kept Checked.
        let unknown = node(HirType::I64, HirExprKind::Param(axle_hir::ParamId::new(0)));
        let body_stmt = var_decl(2, index_read(8, 1, unknown));
        let checks = run_and_collect(func(HirBlock::new(vec![body_stmt], Span::dummy())));
        assert_eq!(checks, vec![BoundsCheckPolicy::Checked]);
    }

    #[test]
    fn test_run_lcg_modulo_index_proves_nonneg_and_elides() {
        // let seed = 12345;
        // while (true) {
        //     seed = (seed * 1103515245) % 2147483647;   // stays >= 0
        //     let x = arr[seed % 20000];                  // ∈ [0,19999]
        // }                                               // arr : i32[20000]
        // The fixpoint widens `seed` to [0, +inf); `seed % 20000` then
        // fits [0,20000). This is the master lever from the bench audit.
        let seed_decl = var_decl(0, int_lit(12345));
        let lcg = arith(
            ArithOp::Mod,
            arith(ArithOp::Mul, local_read(0), int_lit(1103515245)),
            int_lit(2147483647),
        );
        let assign = node(
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: axle_hir::HirLValue::Local(LocalId::new(0)),
                value: Box::new(lcg),
            }),
        );
        let idx = arith(ArithOp::Mod, local_read(0), int_lit(20000));
        let use_stmt = var_decl(2, index_read(20000, 1, idx));
        let while_body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(assign), Span::dummy()),
                use_stmt,
            ],
            Span::dummy(),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: while_body,
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let checks = run_and_collect(func(HirBlock::new(
            vec![seed_decl, while_stmt],
            Span::dummy(),
        )));
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }

    #[test]
    fn test_run_i32_overflow_accumulator_modulo_index_stays_checked() {
        // let acc : i32 = 1;
        // while (true) {
        //     acc = acc * 3;           // i32: wraps negative at 3^20
        //     let x = arr[acc % 16];   // arr : i32[16]
        // }
        // `acc` widens to [1, +inf); `acc * 3` then overflows i32, so its
        // interval collapses to ⊤ and `acc % 16` spans [-15, 15] — the check
        // must stay Checked (a wrongly-elided one is the OOB write bug-hunter
        // found). Registered as an i32 local so `env_set` clamps the store too.
        let acc_decl = var_decl(0, int_lit_i32(1));
        let mul = arith_i32(ArithOp::Mul, local_read_i32(0), int_lit_i32(3));
        let assign = node(
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: axle_hir::HirLValue::Local(LocalId::new(0)),
                value: Box::new(mul),
            }),
        );
        let idx = arith_i32(ArithOp::Mod, local_read_i32(0), int_lit_i32(16));
        let use_stmt = var_decl(2, index_read(16, 1, idx));
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: HirBlock::new(
                    vec![
                        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy()),
                        use_stmt,
                    ],
                    Span::dummy(),
                ),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let f = func_with_locals(
            HirBlock::new(vec![acc_decl, while_stmt], Span::dummy()),
            &[(0, HirType::I32), (2, HirType::I32)],
        );
        assert_eq!(run_and_collect(f), vec![BoundsCheckPolicy::Checked]);
    }

    #[test]
    fn test_run_i32_lcg_modulo_index_stays_checked() {
        // The same LCG as the i64 elision test, but at i32 width: `seed *
        // 1103515245` overflows i32 immediately, so the product is ⊤, the
        // modulo is symmetric, and the index cannot be proven non-negative —
        // Checked. (In i64 the product fits, so it elides; here it must not.)
        let seed_decl = var_decl(0, int_lit_i32(12345));
        let lcg = arith_i32(
            ArithOp::Mod,
            arith_i32(ArithOp::Mul, local_read_i32(0), int_lit_i32(1103515245)),
            int_lit_i32(2147483647),
        );
        let assign = node(
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: axle_hir::HirLValue::Local(LocalId::new(0)),
                value: Box::new(lcg),
            }),
        );
        let idx = arith_i32(ArithOp::Mod, local_read_i32(0), int_lit_i32(20000));
        let use_stmt = var_decl(2, index_read(20000, 1, idx));
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: HirBlock::new(
                    vec![
                        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy()),
                        use_stmt,
                    ],
                    Span::dummy(),
                ),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let f = func_with_locals(
            HirBlock::new(vec![seed_decl, while_stmt], Span::dummy()),
            &[(0, HirType::I32), (2, HirType::I32)],
        );
        assert_eq!(run_and_collect(f), vec![BoundsCheckPolicy::Checked]);
    }

    /// The reserved id is refused as a key, so two synthetic nodes cannot
    /// share one fact.
    ///
    /// Every node built outside lowering carries `HirNodeId::SYNTHETIC`, and
    /// the union in `run` is keyed on ids being unique per node. This one is
    /// not: a mark filed under it would answer for every unminted node in the
    /// program, and codegen reads that answer to drop a bounds check.
    #[test]
    fn test_mark_nonneg_synthetic_id_records_nothing() {
        let ctx = RangeCtx::for_test(HashSet::new());
        ctx.mark_nonneg(HirNodeId::SYNTHETIC, Interval::constant(7));
        ctx.mark_return(HirNodeId::SYNTHETIC, Interval::constant(7));
        assert!(
            ctx.nonneg.borrow().is_empty() && ctx.ret_ranges.borrow().is_empty(),
            "the reserved id must not become a key — it is shared by every \
             node no minter issued"
        );
    }

    /// The control: a minted id records, so the refusal above is a refusal and
    /// not a recorder that files nothing.
    #[test]
    fn test_mark_nonneg_minted_id_records_its_interval() {
        let ctx = RangeCtx::for_test(HashSet::new());
        ctx.mark_nonneg(HirNodeId::FIRST, Interval::constant(7));
        ctx.mark_return(HirNodeId::FIRST, Interval::constant(7));
        assert_eq!(ctx.nonneg.borrow().len(), 1);
        assert_eq!(ctx.ret_ranges.borrow().len(), 1);
    }
}

//! The range pass driver: interprets each rewritable body to its fixpoint and
//! publishes the non-negativity and loop-guard facts it recorded.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_interval::Interval;

use axle_hir::program::{HirFunction, HirLoopGuardRanges, HirProgram};
use axle_hir::query::return_sites::return_value_nodes;

use axle_sema_facts::int::ty_range::int_type_range;

use super::collect::{collect_poisoned, collect_rewritten_params, collect_widen_thresholds};
use super::env::param_slot;
use super::expression_facts::ExpressionFacts;
use super::{env, interp, sealed_tables, CalleeSummaries, RangeCtx, RangeMode};

/// Entry point — stamp `BoundsCheckPolicy::Elided` on every provably
/// in-bounds index across the program's user functions. Skips native /
/// machine / carried-template bodies (mirrors `div_guard`): machine frames are
/// rewritten before this phase, and native / carried bodies carry no
/// user-authored index loops to optimise.
pub(crate) fn run(program: &mut HirProgram) {
    // Node-ids proven `>= 0` with their interval, accumulated across functions
    // then assigned after the mutable-borrow loop closes. A flat union is
    // correct because a *minted* node-id is program-globally unique and never
    // re-issued, so no key repeats — `HirNodeId::names_one_node` keeps the
    // one id outside that space from being a key at all.
    let mut nonneg_all: HashMap<HirNodeId, Interval> = HashMap::new();
    let mut loop_guards_all: HashMap<HirNodeId, HirLoopGuardRanges> = HashMap::new();
    // Only what the signatures and field types declare: a declared window holds
    // without a premise, so reading it needs no summary and no other analysis.
    // Taken before the loop, which holds the bodies mutably.
    let declared = CalleeSummaries::declared_windows_of(program);
    for f in program.iter_rewritable_functions_mut() {
        // The intraprocedural pass seeds no parameter: a `Param` read is ⊤,
        // so nothing is proven from a parameter's value. `nonneg_params`
        // supplies the interprocedural seeds in a later re-interpretation.
        let marks = interpret_function(f, HashMap::new(), declared.clone(), RangeMode::Stamp);
        nonneg_all.extend(marks.nonneg);
        loop_guards_all.extend(marks.loop_guards);
    }
    program.set_nonneg_values(nonneg_all);
    program.set_loop_guard_ranges(loop_guards_all);
}

/// The window proof: interpret every body that holds a store check of a bounded
/// slot and withdraw each one its interval proves.
///
/// Mandatory, unlike [`run`]: it reads nothing an optional pass produces — no
/// parameter seed, no callee summary beyond the windows the signatures declare —
/// so the verdict is the same at every optimisation level and in the editor.
/// It elides no bounds check and records no fact: [`RangeMode::Window`] writes
/// the one thing it exists to write.
pub(crate) fn prove_windows(program: &mut HirProgram) {
    let callees = CalleeSummaries::declared_windows_of(program);
    for f in program
        .functions
        .iter_mut()
        .filter(|f| f.is_window_judged_body())
    {
        if !f.holds_window_checks() {
            continue;
        }
        let _ = interpret_function(f, HashMap::new(), callees.clone(), RangeMode::Window);
    }
}

/// Re-interpret a single stamped function with `param_seeds` initialising its
/// parameter reads, returning the additional non-negativity marks its body
/// proves. Skips the bodies [`run`] skips (machine frame / carried generic body):
/// a machine frame is a coroutine machine whose parameter is the frame pointer,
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
    callees: &CalleeSummaries,
) -> RangeMarks {
    if !f.is_rewritable_body() {
        return RangeMarks::default();
    }
    interpret_function(f, param_seeds, callees.clone(), RangeMode::Stamp)
}

/// Interpret one function body to the range fixpoint under `param_ranges`
/// (empty for the intraprocedural pass), stamping `BoundsCheckPolicy::Elided`
/// on its provably-in-bounds indices and returning the `HirNodeId → Interval`
/// non-negativity marks recorded at the positions codegen reads (a `Call`
/// argument, a `Div` / `Mod` operand).
///
/// A seed describes a parameter's value **on entry** and a `Param` read answers
/// it for the whole body, so a parameter the body writes is dropped from the
/// seeds: after `v = v - 4` the read would still say what `v` held before.
pub(super) fn interpret_function(
    f: &mut HirFunction,
    mut param_ranges: HashMap<ParamId, Interval>,
    callees: CalleeSummaries,
    mode: RangeMode,
) -> RangeMarks {
    let mut local_ranges: HashMap<LocalId, Interval> = f
        .locals
        .iter()
        .filter_map(|l| int_type_range(&l.ty).map(|iv| (l.id, iv)))
        .collect();
    // A guard narrows a parameter in the environment under its slot, which a store
    // confines to the parameter's type like a local's.
    local_ranges.extend(f.params.iter().filter_map(|p| {
        let slot = param_slot(p.id)?;
        let window = int_type_range(&p.ty)?;
        Some((slot, window))
    }));
    let declared_windows: HashMap<LocalId, Interval> = f
        .locals
        .iter()
        .filter_map(|l| {
            let window = l.ty.declared_window()?.window()?;
            Some((l.id, window.interval()))
        })
        .collect();
    let rewritten = collect_rewritten_params(&f.body);
    let rewritten_locals = f.body.binding_writes().locals;
    let held_ranges: HashSet<LocalId> = f
        .locals
        .iter()
        .filter(|l| l.ty.range_elem().is_some() && !rewritten_locals.contains(&l.id))
        .map(|l| l.id)
        .collect();
    param_ranges.retain(|id, _| !rewritten.contains(id));
    seed_declared_windows(f, &mut param_ranges);
    let poisoned = collect_poisoned(&f.body);
    let widen_thresholds = collect_widen_thresholds(&f.body, &callees);
    let mut ctx = RangeCtx {
        poisoned,
        local_ranges,
        declared_windows,
        widen_thresholds,
        param_ranges,
        rewritten_params: rewritten,
        held_ranges,
        element_ranges: RefCell::new(HashMap::new()),
        nonneg: RefCell::new(HashMap::new()),
        ret_ranges: RefCell::new(HashMap::new()),
        loop_guards: RefCell::new(HashMap::new()),
        callees,
        jump_frames: RefCell::default(),
        expression_facts: ExpressionFacts::default(),
    };
    ctx.expression_facts = ExpressionFacts::collect(&ctx, &f.body);
    // Computed against the context it joins, so the first evaluation of a stored
    // value sees no table intervals at all.
    ctx.element_ranges = RefCell::new(sealed_tables::element_ranges(&ctx, &f.body));
    // The **function-body** entry point, not `exec_block`: a body's trailing
    // expression is a return value and has to be recorded as one, and only a
    // caller holding the `HirFunction` can tell it apart from a nested block's
    // value.
    let _ = interp::exec_function_body(&ctx, f, env::Env::new(), mode);
    let marks = RangeMarks {
        nonneg: ctx.nonneg.into_inner(),
        returns: ctx.ret_ranges.into_inner(),
        loop_guards: ctx.loop_guards.into_inner(),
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

/// Seed every bounded parameter with its declared window, met with whatever
/// seed the interprocedural pass already holds for it.
///
/// Added **after** the rewritten parameters are dropped from the seeds, because a
/// window is a promise about every value the parameter holds, not only the one it
/// entered with: each store into it goes through the window check. The premise
/// stands for each call because every argument went through the same check on
/// the way in.
fn seed_declared_windows(f: &HirFunction, param_ranges: &mut HashMap<ParamId, Interval>) {
    for param in &f.params {
        let Some(declared) = param.ty.declared_window() else {
            continue;
        };
        let Some(window) = declared.window() else {
            continue;
        };
        let window = window.interval();
        param_ranges
            .entry(param.id)
            .and_modify(|seed| *seed = seed.meet(window))
            .or_insert(window);
    }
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
    /// The operand intervals of every `while` guard, keyed by the guard's node —
    /// what [`HirProgram::loop_guard_ranges`] is built from.
    pub(crate) loop_guards: HashMap<HirNodeId, HirLoopGuardRanges>,
}

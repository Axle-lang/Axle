//! Env-gated tracing for the relational bounds pass — a diagnostics aid, never
//! part of the contract.
//!
//! Off by default and **zero cost** when off: [`enabled`] caches a single
//! `AtomicU8` probe of the `AXLE_REL_TRACE` environment variable, and the
//! [`rel_trace!`] macro evaluates its `format!` arguments only once that probe
//! is `true`. Set `AXLE_REL_TRACE=1` to log, per function, why the pass bailed,
//! whether its solve converged, and — at each interprocedural call site / bound
//! query — the composed `query_diff` answer and the elide/keep decision with its
//! reason. It is the trace that localises *where* a loop-carried
//! `size ≤ recv.size()` edge is lost (established pre-loop, dropped at a header
//! merge) before a fix is written.

use std::env;
use std::fmt::Debug;
use std::sync::atomic::{AtomicU8, Ordering};

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::Reason;

/// The axis these records are about, spelled once.
/// The switch. `AXLE_REL_TRACE` (any value) turns the trace on.
const TRACE_ENV: &str = "AXLE_REL_TRACE";

/// `0` off, `1` on, `2` not-yet-probed. Cached so the env lookup happens once.
static STATE: AtomicU8 = AtomicU8::new(2);

/// Whether relational tracing is on — a cached probe of `AXLE_REL_TRACE`. The
/// first call reads the environment; every later call is a relaxed atomic load.
pub(super) fn enabled() -> bool {
    match STATE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => {
            let on = env::var_os(TRACE_ENV).is_some();
            STATE.store(on as u8, Ordering::Relaxed);
            on
        }
    }
}

/// Log a relational-pass trace line to stderr, but only when `AXLE_REL_TRACE` is
/// set. The arguments are formatted lazily — nothing is computed when off.
macro_rules! rel_trace {
    ($($arg:tt)*) => {
        if $crate::hir_analyses::relational::trace::enabled() {
            eprintln!("[rel] {}", format!($($arg)*));
        }
    };
}

pub(super) use rel_trace;

use axle_hir::HirNodeId;

use axle_sema_kernel::bounds::{Obligation, Verdict};
use axle_sema_kernel::relational::ScaleOutcome;

use crate::hir_analyses::relational::invariant::{InvEdge, Refusal};

/// Trace one edge harvested into a call site's interface facts — the caller
/// proved `hi − lo ≤ c` over the callee's canonical interface keys. This is the
/// trace that localises *where* a loop-carried relation is lost (proven pre-loop,
/// dropped at a back-edge merge): a missing edge here is why the callee gained
/// no entry precondition.
pub(super) fn interface_edge(fname: &str, node: HirNodeId, hi: u32, lo: u32, c: i128) {
    rel_trace!("iface `{fname}` {node:?} k{hi}-k{lo} <= {c}");
}

/// Trace the get/set fault discharge at one call site, by half. A read keeps its
/// nullable box unless *both* bounds are proven, and the interface-edge trace
/// above shows only the edges that came out finite — so a missing bound there is
/// indistinguishable from a call the bridge never looked at. The two halves fail
/// for opposite reasons (no length relation vs no floor on the index) and want
/// opposite fixes, which is why they are reported apart.
pub(super) fn fault_discharge(fname: &str, node: HirNodeId, v: Verdict) {
    record(|| Decision {
        pass: "relational",
        function: None,
        node: Some(node),
        subject: Subject::FaultDisposition,
        outcome: if v.proven() {
            Outcome::Applied(Reason::RelationalUpperAndLower)
        } else if !v.upper {
            Outcome::Declined(Blocker::NoUpperRelation)
        } else {
            Outcome::Declined(Blocker::IndexNotProvenNonNegative)
        },
        detail: format!("upper={} lower={}", v.upper, v.lower),
    });
    rel_trace!(
        "discharge `{fname}` {node:?} upper={} lower={} => {}",
        v.upper,
        v.lower,
        if v.proven() { "DISCHARGED" } else { "kept" }
    );
}

/// Trace what stage 1 came to for one class, stage by stage.
///
/// The invariant pipeline has five places an edge can be dropped: the ctor proves
/// no candidate, the assume-guarantee fixpoint refutes one, an external write or
/// an address escape retracts one, or nothing survives. From the consumer's side
/// all five look the same — an access that keeps its check — so `stage` names
/// which one, and the counts separate an edge that was lost from one never
/// proposed.
pub(super) fn invariant_stage(class: u32, stage: &str, before: usize, after: usize) {
    rel_trace!("inv T{class} {stage}: {before} -> {after}");
}

/// Trace one stage's edge list in full, labelled by `stage`.
///
/// The counts say how many edges a stage keeps; only the edges themselves say
/// whether the *one* an access needs is among them — a `mask == cap - 1`
/// published without the `cap >= 1` that floors it bounds nothing, and the two
/// read identically by count. On the candidate list it separates the other pair
/// that reads alike: an edge the constructor never proved, from one it proved in
/// a shape the positivity filter does not read.
pub(super) fn invariant_edges(class: u32, stage: &str, edges: &[InvEdge]) {
    if !enabled() {
        return;
    }
    for (hi, lo, c) in edges {
        rel_trace!("inv T{class} {stage} {hi:?} - {lo:?} <= {c}");
    }
}

/// Trace the positivity sub-stage: which fields the constructor offered as
/// `>= 1` seeds, and which of them survived the refinement.
///
/// Positivity is reported apart from the relational edges because it is the one
/// premise a *relation* cannot supply: `mask == cap - 1` bounds nothing until
/// something floors `cap`, and an empty seed list therefore silently disables
/// every masked-index elision in the class while the relational edge counts look
/// healthy.
pub(super) fn positivity_seeds(class: u32, seeds: &[u32], kept: &[u32]) {
    rel_trace!("inv T{class} positivity seeds={seeds:?} kept={kept:?}");
}

/// Trace the bounds decision at one index access, by half.
///
/// Without this line, a container method that pays every check and one the engine
/// never visited read identically from outside — and the two want opposite
/// investigations, so both are reported: an access with a verdict was posed and
/// refused, an access with none was never reached
/// ([`bounds_unlifted`]). The halves are kept apart for the reason [`Verdict`]
/// keeps them apart: a missing length relation and a missing floor on the index
/// are different bugs.
pub(super) fn bounds_decision(
    fname: &str,
    seq: usize,
    node: usize,
    hir_node: HirNodeId,
    o: &Obligation,
    v: Verdict,
) {
    // The journal gets the same verdict the trace line reports. Two consumers,
    // one decision: a stderr stream for a human watching a build, and a record
    // a tool can query afterwards. Naming the *missing half* is what the trace
    // line could only imply — `upper=false lower=true` is a shape a reader had
    // to interpret, `NoUpperRelation` is an answer.
    record(|| Decision {
        pass: "relational",
        function: None,
        node: Some(hir_node),
        subject: Subject::BoundsCheck,
        outcome: if v.proven() {
            Outcome::Applied(Reason::RelationalUpperAndLower)
        } else if !v.upper {
            Outcome::Declined(Blocker::NoUpperRelation)
        } else {
            Outcome::Declined(Blocker::IndexNotProvenNonNegative)
        },
        detail: format!(
            "#{seq} idx=k{} shift={:?} off={} bound={:?} upper={} lower={}",
            o.index.base, o.index.shift, o.index.off, o.bound, v.upper, v.lower
        ),
    });
    rel_trace!(
        "bounds `{fname}` #{seq} n{node} idx=k{} shift={:?} off={} len={:?} upper={} lower={} => {}",
        o.index.base,
        o.index.shift,
        o.index.off,
        o.bound,
        v.upper,
        v.lower,
        if v.proven() { "ELIDED" } else { "kept" }
    );
}

/// Trace an access the solver never reached: its node has no lifted state, so no
/// obligation was even posed. Distinguishing it from a posed-and-refused
/// obligation is the whole point — one is a dataflow gap (an unreachable or
/// barrier-cut node), the other a missing relation.
pub(super) fn bounds_unlifted(fname: &str, seq: usize, node: usize, hir_node: HirNodeId) {
    // Not a refused obligation — one that was never posed. The distinction is
    // the difference between "the relation is missing" and "the dataflow never
    // reached here", and it sends a reader to two different places.
    record(|| Decision {
        pass: "relational",
        function: None,
        node: Some(hir_node),
        subject: Subject::BoundsCheck,
        outcome: Outcome::Declined(Blocker::ObligationNeverPosed),
        detail: format!("#{seq} no lifted state at this access"),
    });
    rel_trace!("bounds `{fname}` #{seq} n{node} no lifted state => kept");
}

/// Trace one candidate that survived the whole-program refinement. The count
/// alone says how many assumptions held; this says *which*, which is the only
/// way to tell a candidate that was never proposed from one that was proposed
/// and refuted — two failures needing opposite fixes.
pub(super) fn wp_survivor(fname: &str, c: &impl Debug) {
    rel_trace!("survivor `{fname}` {c:?}");
}

/// Trace a loop-invariant candidate's two halves separately. They fail for
/// opposite reasons — a base case missing means the fact is not true on entry
/// (often a binding declared *inside* the loop), a step missing means the body
/// does not re-establish it — and the pair is invisible in the survivor count.
pub(super) fn wp_loop_check(fname: &str, header: usize, hi: u32, lo: u32, base: bool, step: bool) {
    rel_trace!("loopchk `{fname}` @{header} k{hi}-k{lo}<=0 base={base} step={step}");
}

/// Trace one product transfer's outcome. It fails *silently* when a premise is
/// unproven, and the two failures need opposite fixes — a missing lower bound
/// versus a base with no constant ceiling — so the outcome is what tells them
/// apart.
pub(super) fn product_gate(target: u32, base: u32, k: i128, c: i128, outcome: ScaleOutcome) {
    rel_trace!("product k{target} = k{base}*{k}+{c} => {outcome:?}");
}

/// Trace how many whole-program candidates were proposed — loop invariants whose
/// base case is reachable but whose header loses them, plus entry preconditions
/// not yet proven at every call site.
pub(super) fn wp_candidates(n: usize) {
    rel_trace!("whole-program: {n} candidate(s) proposed");
}

/// Trace that the candidate set exceeded its budget and was dropped wholesale —
/// the cap is never silent, so a missing elision can be traced to it.
pub(super) fn wp_over_budget(n: usize) {
    rel_trace!("whole-program: {n} candidates over budget — dropped, checks kept");
}

/// Trace that the world is not closed, so no interprocedural guess is trusted.
pub(super) fn wp_open_world() {
    rel_trace!("whole-program: open world (indirect / trait call) — no candidates");
}

/// Trace how many survived the joint verification (0 = the ordinary per-function
/// solve stands).
pub(super) fn wp_verified(n: usize, rounds: u32) {
    rel_trace!("whole-program: {n} verified in {rounds} round(s)");
}

/// Trace the shape of one per-function solve — CFG size, tracked keys, rounds to
/// convergence. The round count is the compile-latency signal: a solve that only
/// settles after the widening delay is one whose bounds loosen monotonically, and
/// every round before the delay was spent reaching the same answer.
pub(super) fn solve_shape(nodes: usize, keys: usize, iterations: u32, converged: bool) {
    rel_trace!("solve n={nodes} keys={keys} iters={iterations} converged={converged}");
}

/// Trace that a function's per-function relational solve did not converge (or the
/// CFG bailed), so nothing is trusted for its call sites.
pub(super) fn no_converge(fname: &str) {
    rel_trace!("`{fname}`: relational solve did not converge / bailed (nothing trusted)");
}

/// Trace that a container function gained `n` assumable entry preconditions
/// `size <= recv.size()` (every call site discharged it).
pub(super) fn entry_bounds(fname: &str, n: usize) {
    rel_trace!("entry_facts `{fname}`: gained {n} precondition(s) size<=recv.size()");
}

/// One candidate withdrawn by one method, and the route it went out by.
///
/// `assume-guarantee verify: 16 -> 2` says a set shrank; this says which method
/// took which edge, what it did prove instead, and what would let it through.
/// The three routes are three different repairs, so a reader who greps one is
/// not reading the other two.
pub(super) fn invariant_refusal(class: u32, method: &str, refusal: Refusal, e: InvEdge) {
    if !enabled() {
        return;
    }
    let proved = match refusal {
        Refusal::NotReProven { proven } => format!(" (proved {proven}, needed {})", e.2),
        Refusal::Unmodellable | Refusal::TermNotNamed => String::new(),
    };
    eprintln!(
        "[rel] inv T{class} refuse[{}] by {method}: {:?} - {:?} <= {}{proved} — {}",
        refusal.label(),
        e.0,
        e.1,
        e.2,
        refusal.what_would_unblock()
    );
}

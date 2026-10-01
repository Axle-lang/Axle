//! Loop fixpoint helper for the ownership walker.
//! `walk_loop_body_fixpoint` re-runs the body until the binding
//! lattice converges (cap of 8 turns). `collect_body_locals` is the
//! support visitor that lets the fixpoint forget body-local bindings
//! between iterations so a fresh `let b = …` rebind doesn't smear
//! iter N's terminal state into iter N+1's entry.

use std::env;

use axle_hir::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_kernel::dataflow;

use super::walk_block;
use crate::hir_checks::ownership::flow::state::{dedupe_errors_from, State};
use crate::hir_checks::ownership::flow::tracker::Tracker;

/// When set, logs a stderr note if the ownership flow lattice hits the
/// fixpoint cap without converging (some E05xx diagnostics may then be
/// missed). Off by default — a diagnostics aid, not part of the contract.
const DEBUG_FIXPOINT_ENV: &str = "AXLE_DEBUG_OWNERSHIP_FIXPOINT";

/// Walking once with the entry state misses any binding that gets
/// consumed during iteration N and read on iteration N+1
/// (`while (cond) { consume(p); }` would let the second iteration's
/// read of `p` slip through silently). The fix iterates until the
/// state ceases to change — bindings that diverge across iterations
/// settle into `MaybeConsumed` via `meet`, which the existing
/// diagnostic path already flags.
///
/// Hard cap of `MAX_LOOP_ITERS = 8` so a malformed lattice can
/// never spin the analyser. The lattice has 6 reachable states per
/// binding, so 8 iterations is enough for any realistic program;
/// hitting the cap silently widens to the last computed state
/// (still sound — never UB).
///
/// **Diagnostic dedup**: a use-after-free inside the body fires
/// the same `(code, span)` once per iteration. We snapshot
/// `errors.len()` before iterating and dedupe the new tail by
/// `(code, span)` after convergence — keeps the user-facing
/// output to one diagnostic per real source location regardless
/// of how many iterations the lattice took to settle.
///
/// **Defer interaction**. Each `walk_block` call on the body
/// pushes its own deferred-frames layer and drains it at the end
/// of that single iteration — so any `defer` registered inside
/// the body fires once per iteration on the per-iteration exit
/// state, then the meet folds that exit state back into the
/// fixpoint entry. A `defer` whose body reads a loop-body local
/// that the post-iteration `leave_scope` then reports and evicts is
/// modelled correctly because the deferred walk runs **before**
/// it (inside `walk_block` itself). Hoisting `leave_scope` into
/// `walk_block`'s tail must keep that ordering, or the deferred
/// walk would observe a forgotten state.
pub(super) fn walk_loop_body_fixpoint(t: &mut Tracker<'_>, body: &HirBlock, state: &mut State) {
    const MAX_LOOP_ITERS: u32 = 8;
    let errors_before = t.errors.len();
    // Body-introduced `let` bindings are scope-local to one iteration: a
    // `let b = make_box(); consume(b);` rebinds `b` each turn, so iter N's
    // `Consumed` must not leak into iter N+1 via the meet. Collect the
    // body-locals once, forget them before each meet.
    let mut body_locals: Vec<u32> = Vec::new();
    collect_block_locals(body, &mut body_locals);

    // The kernel's `iterate_to_fixpoint`, with the lattice as the step closure:
    // each round re-walks the body from a clone of the entry state (pushing
    // diagnostics into `t.errors` as a side effect), forgets the body-locals so
    // a rebind starts from a clean slot, and joins back via `meet`.
    let outcome = dataflow::iterate_to_fixpoint(state.clone(), MAX_LOOP_ITERS, |prev| {
        let mut next = prev.clone();
        walk_block(t, body, &mut next);
        t.leave_scope(&mut next, &body_locals);
        next.meet(prev)
    });
    // Hitting the cap is sound: the lattice widens to the last computed state,
    // which may miss a diagnostic but never reports a false one, so the walk
    // keeps that widening. `widened` names it as such, so the read is never a
    // `state` taken behind an unconverged flag.
    let (converged, iterations) = (outcome.converged, outcome.iterations);
    *state = outcome.widened();
    // `AXLE_DEBUG_OWNERSHIP_FIXPOINT=1` logs to stderr so a user can confirm
    // whether the cap ever fires.
    if !converged && iterations == MAX_LOOP_ITERS && env::var_os(DEBUG_FIXPOINT_ENV).is_some() {
        eprintln!(
            "axle: ownership flow lattice widened after {} iterations \
             on a loop body at {:?}; some E05xx diagnostics may be missed",
            MAX_LOOP_ITERS, body.span
        );
    }
    dedupe_errors_from(t.errors, errors_before);
}

/// Recursively gather every `LocalId` introduced by a
/// `VariableDecl` reachable from `block` — through nested control
/// flow (`if`/`while`/`for`/`switch`) **and** through expression
/// positions that can contain blocks (a `let`-rhs whose initialiser
/// is a `Block` expression, a `match` arm body, …).
///
/// Two callers consume the list :
///
/// - `walk_loop_body_fixpoint` forgets these between iterations so
///   the lattice doesn't smear a body-local's terminal state into
///   the next turn's entry.
/// - `walk_stmt`'s `If` / `TryCatch` / `TryResources`
///   arms forget per-arm bindings before the branch `meet`, so the
///   join state never carries entries for locals that are not in
///   scope after the branch.
///
/// Implementation rides `HirVisit` so every nested `HirStmt` /
/// `HirExpr` reachable from the body is visited automatically —
/// adding a new HIR variant that can carry a `VariableDecl`
/// inherits coverage without touching this collector.
pub(super) fn collect_block_locals(block: &HirBlock, out: &mut Vec<u32>) {
    use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

    struct Collector<'a> {
        out: &'a mut Vec<u32>,
    }

    impl<'a> HirVisit for Collector<'a> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(v) = &stmt.kind {
                self.out.push(v.local.0);
            }
            walk_hir_stmt(self, stmt);
        }
    }

    let mut c = Collector { out };
    walk_hir_block(&mut c, block);
}

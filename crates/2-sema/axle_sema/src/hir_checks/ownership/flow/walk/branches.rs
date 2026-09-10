//! Loop fixpoint helper for the ownership walker.
//! `walk_loop_body_fixpoint` re-runs the body until the binding
//! lattice converges (cap of 8 turns). `collect_body_locals` is the
//! support visitor that lets the fixpoint forget body-local bindings
//! between iterations so a fresh `let b = …` rebind doesn't smear
//! iter N's terminal state into iter N+1's entry.

use axle_hir::{HirBlock, HirStmt, HirStmtKind};

use super::walk_block;
use crate::hir_checks::ownership::flow::state::{dedupe_errors_from, State};
use crate::hir_checks::ownership::flow::tracker::Tracker;

/// When set, logs a stderr note if the ownership flow lattice hits the
/// fixpoint cap without converging (some E05xx diagnostics may then be
/// missed). Off by default — a diagnostics aid, not part of the contract.
const DEBUG_FIXPOINT_ENV: &str = "AXLE_DEBUG_OWNERSHIP_FIXPOINT";

/// Walk a loop body to fixpoint.
///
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
/// that the post-iteration `forget_local_keys` then evicts is
/// modelled correctly because the deferred walk runs **before**
/// the forget (inside `walk_block` itself). A future change that
/// hoists `forget_local_keys` into `walk_block`'s tail must keep
/// that ordering or the deferred walk would observe a forgotten
/// state.
pub(super) fn walk_loop_body_fixpoint(t: &mut Tracker<'_>, body: &HirBlock, state: &mut State) {
    const MAX_LOOP_ITERS: u32 = 8;
    let errors_before = t.errors.len();
    // Body-introduced `let` bindings are scope-local to one
    // iteration: a `let b = make_box(); consume(b);` shape rebinds
    // `b` to a fresh value at the start of every turn, so the
    // analyser must not let iter N's `b: Consumed` (or
    // `MaybeConsumed`) leak into iter N+1's entry state via the
    // fixpoint meet. Collect once before iterating; forget after
    // each `walk_block` and before the meet.
    let mut body_locals: Vec<u32> = Vec::new();
    collect_block_locals(body, &mut body_locals);

    // The bounded converge-until-`state == prev` loop is the kernel's
    // `iterate_to_fixpoint`; sema supplies the lattice as the step closure.
    // Each round re-walks the body from a clone of the entry state (pushing
    // any diagnostics into `t.errors` as a side effect), forgets the
    // body-locals so a fresh iteration's rebind starts from a clean slot,
    // and branch-joins with the entry state via `meet` — so bindings that
    // disagree across iterations widen to `MaybeConsumed` (or `Dropped` /
    // etc., per `meet`).
    let outcome =
        axle_sema_kernel::dataflow::iterate_to_fixpoint(state.clone(), MAX_LOOP_ITERS, |prev| {
            let mut next = prev.clone();
            walk_block(t, body, &mut next);
            next.forget_local_keys(&body_locals);
            next.meet(prev)
        });
    *state = outcome.state;
    // Hitting the cap without converging is sound: the lattice widens to
    // the last computed state — it may miss a diagnostic but never reports
    // a false one, and never aborts a legal program. `AXLE_DEBUG_OWNERSHIP_FIXPOINT=1`
    // logs to stderr so a user can confirm whether the cap ever fires.
    if !outcome.converged
        && outcome.iterations == MAX_LOOP_ITERS
        && std::env::var_os(DEBUG_FIXPOINT_ENV).is_some()
    {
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

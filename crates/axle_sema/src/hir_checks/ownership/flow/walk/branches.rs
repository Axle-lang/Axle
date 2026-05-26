//! Loop fixpoint + switch-fold helpers for the ownership walker.
//! `walk_loop_body_fixpoint` re-runs the body until the binding
//! lattice converges (cap of 8 turns); `walk_switch_branches`
//! branch-clones the entry state per case + default and meets the
//! post-arm states. `collect_body_locals` is the support visitor
//! that lets the fixpoint forget body-local bindings between
//! iterations so a fresh `let b = …` rebind doesn't smear iter N's
//! terminal state into iter N+1's entry.

use super::super::state::{dedupe_errors_from, State};
use super::super::tracker::Tracker;
use super::walk_block;
use axle_hir::{HirBlock, HirStmt, HirStmtKind};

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

    let mut iterations = 0;
    let mut converged = false;
    for _ in 0..MAX_LOOP_ITERS {
        iterations += 1;
        let prev = state.clone();
        walk_block(t, body, state);
        // Drop body-local entries before the meet so a fresh
        // iteration's rebind starts from a clean slot rather than
        // widening with the previous iteration's terminal state.
        state.forget_local_keys(&body_locals);
        // Branch-join the post-body state with the entry state, so
        // bindings that disagree across iterations widen to
        // `MaybeConsumed` (or `Dropped` / etc., per `meet`).
        *state = state.meet(&prev);
        if *state == prev {
            converged = true;
            break;
        }
    }
    // If we hit the cap without converging, the lattice silently
    // widens to the last computed state — still sound, but might
    // miss a diagnostic the next iteration would have surfaced.
    // Surface the cap hit in debug builds so a regression that
    // explodes lattice depth is visible during development. Release
    // stays silent because soundness isn't affected and the cap
    // hit is benign for realistic programs (lattice has 6 reachable
    // states per binding) — but the
    // `AXLE_DEBUG_OWNERSHIP_FIXPOINT=1` env var opts in to a
    // release-time stderr log so a user investigating ownership
    // diagnostics on their own code can confirm whether the cap
    // ever fires.
    if !converged && iterations == MAX_LOOP_ITERS {
        debug_assert!(
            converged,
            "ownership flow lattice did not converge within {} iterations \
             on a loop body at {:?} — widened state may miss a diagnostic; \
             investigate if this fires on user code",
            MAX_LOOP_ITERS, body.span
        );
        if std::env::var_os("AXLE_DEBUG_OWNERSHIP_FIXPOINT").is_some() {
            eprintln!(
                "axle: ownership flow lattice widened after {} iterations \
                 on a loop body at {:?}; some E05xx diagnostics may be missed",
                MAX_LOOP_ITERS, body.span
            );
        }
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
/// - `walk_stmt`'s `If` / `Switch` / `TryCatch` / `TryResources`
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

/// Walk every case + the default of a `switch` from a clone of
/// the entry state, then fold the post-arm states via `meet`.
/// Extracted from `walk_stmt` to keep that match short.
pub(super) fn walk_switch_branches(
    t: &mut Tracker<'_>,
    sw: &axle_hir::HirSwitchStmt,
    entry: State,
) -> State {
    let mut merged: Option<State> = None;
    for c in &sw.cases {
        let mut s = entry.clone();
        walk_block(t, &c.body, &mut s);
        let mut case_locals: Vec<u32> = Vec::new();
        collect_block_locals(&c.body, &mut case_locals);
        s.forget_local_keys(&case_locals);
        merged = Some(match merged {
            None => s,
            Some(m) => m.meet(&s),
        });
    }
    if let Some(d) = &sw.default {
        let mut s = entry.clone();
        walk_block(t, d, &mut s);
        let mut default_locals: Vec<u32> = Vec::new();
        collect_block_locals(d, &mut default_locals);
        s.forget_local_keys(&default_locals);
        merged = Some(match merged {
            None => s,
            Some(m) => m.meet(&s),
        });
    }
    merged.unwrap_or(entry)
}

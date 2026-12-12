//! Loop fixpoint for the ownership walker.
//!
//! `walk_loop_fixpoint` iterates a loop's **cycle** — the header test, the
//! body, the latch — together until the binding lattice converges (within a
//! bound argued from the loop's size), so the header is a node of the cycle
//! rather than a prologue walked once. `collect_block_locals` is the support visitor that lets the fixpoint
//! forget body-local bindings between iterations so a fresh `let b = …` rebind
//! does not smear iter N's terminal state into iter N+1's entry.

use axle_hir_core::ids::LocalId;

use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_facts::cfg::loop_parts::{LoopParts, TestOrder};
use axle_sema_kernel::dataflow;
use axle_sema_kernel::dataflow::loop_cycle::{CycleVerdict, TurnBound};

use super::expr::walk_expr;
use super::walk_block;
use crate::error::SemanticError;
use crate::hir_checks::ownership::flow::state::{dedupe_errors_from, State};
use crate::hir_checks::ownership::flow::tracker::Tracker;
use crate::hir_checks::ownership::loop_size::LoopSize;

/// Walk one loop as the cycle it is: the test and the body are **re-evaluated
/// together** until the binding lattice stabilises.
///
/// The header state is the join of every way into the body — the loop's entry
/// and the latch — so the test is read under what the previous turn left, not
/// under the state the loop was entered with. That is the whole point: a body
/// that consumes a binding makes the *next* turn's test a use-after-consume,
/// and a test walked once before the fixpoint cannot see it.
///
/// ```text
/// cycle:  entry → header(test) → body → update → header …
///                                  │ continue ──► update
/// exit:   the header's false arm, joined with every `break`
/// ```
///
/// Walking once with the entry state misses any binding consumed during
/// iteration N and read on iteration N+1 (`while (cond) { consume(p); }` would
/// let the second iteration's read of `p` in the test and in the body alike
/// slip through silently). Iterating until the state ceases to change settles
/// bindings that diverge across turns into `MaybeConsumed` via `meet`, which
/// the existing diagnostic path already flags.
///
/// # The exit state
///
/// Control leaves a loop on the test's false arm, so the state the code after
/// the loop reads is the header state with the test applied once more. With a
/// test that changes nothing that is the header itself; a test that consumes
/// leaves the consumption visible past the loop. Each `break` is another way
/// out, joined in with the body-locals forgotten: a path that consumed a binding
/// and broke leaves the loop with it consumed, and never reaches the latch.
///
/// # The cap is argued, and a refusal is loud
///
/// The join is a **may** join: the header state climbs from "readable" toward
/// "maybe consumed", so a walk cut short holds *less* consumption than the
/// program reaches, and a later use of a moved binding would be accepted. The
/// turn bound is therefore derived from the height of the binding lattice and
/// the size of the loop ([`State::loop_ascent_steps`]), large enough that a
/// settled walk never meets it. A walk that still does is refused as a typed
/// internal error at the loop's span, never kept as an answer: the state the
/// code after the loop reads falls back to the entry state, and the compile
/// fails, which can reject a valid program and cannot accept an invalid one.
///
/// **Diagnostic dedup**: a use-after-free inside the loop fires the same
/// `(code, span)` once per iteration. We snapshot `errors.len()` before
/// iterating and dedupe the new tail by `(code, span)` after convergence —
/// keeps the user-facing output to one diagnostic per real source location
/// regardless of how many iterations the lattice took to settle.
///
/// **Defer interaction**. Each `walk_block` call on the body pushes its own
/// deferred-frames layer and drains it at the end of that single iteration — so
/// any `defer` registered inside the body fires once per iteration on the
/// per-iteration exit state, then the meet folds that exit state back into the
/// fixpoint header. A `defer` whose body reads a loop-body local that the
/// post-iteration `leave_scope` then reports and evicts is modelled correctly
/// because the deferred walk runs **before** it (inside `walk_block` itself).
/// Hoisting `leave_scope` into `walk_block`'s tail must keep that ordering, or
/// the deferred walk would observe a forgotten state.
pub(super) fn walk_loop_fixpoint(t: &mut Tracker<'_>, cycle: LoopParts<'_>, state: &mut State) {
    let errors_before = t.errors.len();
    let bound = TurnBound::for_ascent(state.loop_ascent_steps(LoopSize::of_parts(&cycle)));
    // Body-introduced `let` bindings are scope-local to one iteration: a
    // `let b = make_box(); consume(b);` rebinds `b` each turn, so iter N's
    // `Consumed` must not leak into iter N+1 via the meet. Collect the
    // body-locals once, forget them before each meet.
    let mut body_locals: Vec<LocalId> = Vec::new();
    collect_block_locals(cycle.body, &mut body_locals);

    // One full turn: the test on the joined header, the body from what the test
    // left, the latch, then the join back into the header. Diagnostics are a
    // side effect, deduped below.
    let mut exits: Vec<State> = Vec::new();
    let mut tested_exit: Option<State> = None;
    let outcome = dataflow::loop_cycle::settle_loop_cycle(state.clone(), bound, |header| {
        let mut next = header.clone();
        // The scope encloses the body alone: a jump written in the test or the
        // update leaves the enclosing loop (`LoopParts`).
        if let (Some(test), TestOrder::BeforeBody) = (cycle.test, cycle.order) {
            walk_expr(t, test, &mut next);
        }
        t.loop_jumps.open(());
        walk_block(t, cycle.body, &mut next);
        let jumps = t.loop_jumps.close().unwrap_or_default();
        exits.extend(jumps.breaks);

        // A `continue` reaches the latch, a `break` does not: the body's end and
        // every `continue` are the ways into the update and back to the header.
        let mut latch = jumps
            .continues
            .iter()
            .fold(next, |latch, continued| latch.meet(continued));
        t.leave_scope(&mut latch, &body_locals);
        if let Some(update) = cycle.update {
            walk_expr(t, update, &mut latch);
        }

        // A `do … while` tests at the latch, so the state it leaves by is the
        // one the test saw, not the header's.
        if let (Some(test), TestOrder::AfterBody) = (cycle.test, cycle.order) {
            walk_expr(t, test, &mut latch);
            tested_exit = Some(match tested_exit.take() {
                Some(earlier) => earlier.meet(&latch),
                None => latch.clone(),
            });
        }
        latch.meet(header)
    });
    let header_exit = match outcome {
        CycleVerdict::Settled(header) => header,
        CycleVerdict::Unsettled(unsettled) => {
            t.errors.push(SemanticError::ownership_loop_unsettled(
                "ownership flow",
                unsettled.turns,
                cycle.body.span,
            ));
            *state = unsettled.entry;
            dedupe_errors_from(t.errors, errors_before);
            return;
        }
    };
    let mut exit = match cycle.order {
        TestOrder::BeforeBody => {
            let mut exit = header_exit;
            if let Some(test) = cycle.test {
                walk_expr(t, test, &mut exit);
            }
            exit
        }
        TestOrder::AfterBody => tested_exit.unwrap_or(header_exit),
    };
    for broken in &mut exits {
        t.leave_scope(broken, &body_locals);
        exit = exit.meet(broken);
    }
    *state = exit;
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
/// - `walk_loop_fixpoint` forgets these between iterations so
///   the lattice doesn't smear a body-local's terminal state into
///   the next turn's entry.
/// - `walk_stmt`'s `If` / `TryCatch`
///   arms forget per-arm bindings before the branch `meet`, so the
///   join state never carries entries for locals that are not in
///   scope after the branch.
///
/// Implementation rides `HirVisit` so every nested `HirStmt` /
/// `HirExpr` reachable from the body is visited automatically —
/// adding a new HIR variant that can carry a `VariableDecl`
/// inherits coverage without touching this collector.
pub(super) fn collect_block_locals(block: &HirBlock, out: &mut Vec<LocalId>) {
    use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

    struct Collector<'a> {
        out: &'a mut Vec<LocalId>,
    }

    impl<'a> HirVisit for Collector<'a> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(v) = &stmt.kind {
                self.out.push(v.local);
            }
            walk_hir_stmt(self, stmt);
        }
    }

    let mut c = Collector { out };
    walk_hir_block(&mut c, block);
}

/// Source-level tests of where a `break` and a `continue` leave a loop to.
#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    /// The shared prologue: an owned parameter the loop under test may consume.
    const PROLOGUE: &str = "fn eat(own xs : i32[]) : void {}\n";

    fn scenario(body: &str) -> String {
        format!("{PROLOGUE}fn run(own xs : i32[]) : void {{\n{body}\n}}\nfn main() : i32 {{ return 0; }}\n")
    }

    #[test]
    fn test_loop_consume_then_break_is_accepted() {
        let source = scenario("for (i of 0..3) { if (i == 2) { eat(own xs); break; } }");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_loop_consume_then_return_is_accepted() {
        let source = scenario("for (i of 0..3) { if (i == 2) { eat(own xs); return; } }");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_loop_consume_without_exit_is_e0505() {
        let source = scenario("for (i of 0..3) { if (i == 2) { eat(own xs); } }");
        assert_eq!(refusals(&source), vec![ErrorCode::E0505]);
    }

    #[test]
    fn test_loop_consume_then_continue_is_e0505() {
        let source = scenario("for (i of 0..3) { if (i == 2) { eat(own xs); continue; } }");
        assert_eq!(refusals(&source), vec![ErrorCode::E0505]);
    }

    #[test]
    fn test_loop_consume_then_break_read_after_the_loop_is_e0505() {
        let source =
            scenario("for (i of 0..3) { if (i == 2) { eat(own xs); break; } }\nlet n = xs.length;");
        assert_eq!(refusals(&source), vec![ErrorCode::E0505]);
    }

    #[test]
    fn test_inner_break_does_not_leave_the_outer_loop_is_e0505() {
        let source =
            scenario("for (i of 0..3) { for (j of 0..3) { if (j == 2) { eat(own xs); break; } } }");
        assert_eq!(refusals(&source), vec![ErrorCode::E0505]);
    }

    #[test]
    fn test_loop_consume_then_outer_break_from_the_inner_loop_is_accepted() {
        let source = scenario(
            "for (i of 0..3) { for (j of 0..3) { if (j == 2) { eat(own xs); return; } } }",
        );
        assert!(accepts(&source), "{:?}", refusals(&source));
    }
}

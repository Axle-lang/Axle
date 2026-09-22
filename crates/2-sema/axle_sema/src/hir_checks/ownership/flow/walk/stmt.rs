//! Statement-level walker for the ownership lattice.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir::query::control_flow::{block_terminates, stmt_terminates};
use axle_hir::{HirStmt, HirStmtKind};

use super::branches::{collect_block_locals, walk_loop_body_fixpoint};
use super::expr::walk_expr;
use super::{meet_all, walk_block, walk_scoped_block};
use crate::error::SemanticError;
use crate::hir_checks::ownership::flow::diagnostics::key_of;
use crate::hir_checks::ownership::flow::state::{BindingKey, BindingState, State};
use crate::hir_checks::ownership::flow::tracker::Tracker;

/// Statement-level walker.
///
/// Match is **exhaustive by construction** — adding a new
/// `HirStmtKind` variant must trigger a compile error here so the
/// invariant stays load-bearing: every HIR walker rides `HirVisit`, and no
/// hand-rolled match cascade decides what to skip.
/// The minimal-tracker policy is **read-only on bindings**: any
/// statement variant that doesn't write a `BindingState` keeps the
/// shape `=> {}` with a justification grouped at the bottom. If a
/// new variant introduces ownership-relevant edges (e.g. a hypothetical
/// `Bind(name = expr)`), it must be wired here, not silently fall through.
pub(super) fn walk_stmt(t: &mut Tracker<'_>, stmt: &HirStmt, state: &mut State) {
    match &stmt.kind {
        HirStmtKind::VariableDecl(v) => {
            if let Some(init) = &v.init {
                walk_expr(t, init, state);
            }
            state.set(BindingKey::Local(v.local.0), BindingState::LiveOwned);
        }
        HirStmtKind::Expression(e) => walk_expr(t, e, state),
        HirStmtKind::Return(Some(e)) => walk_expr(t, e, state),
        HirStmtKind::Return(None) => {}
        HirStmtKind::Free(target) => {
            walk_expr(t, target, state);
            if let Some(key) = target.as_place().and_then(key_of) {
                reject_free_of_borrowed_param(t, key, stmt.span);
                state.set(key, BindingState::Dropped { at: stmt.span });
            }
        }
        HirStmtKind::If(i) => {
            walk_expr(t, &i.condition, state);
            let mut then_state = state.clone();
            walk_scoped_block(t, &i.then_block, &mut then_state);
            let mut else_state = state.clone();
            let mut else_exits = false;
            if let Some(b) = i.else_block() {
                walk_scoped_block(t, b, &mut else_state);
                else_exits = block_terminates(b, false);
            } else if let Some(ei) = i.else_if() {
                walk_stmt(t, ei, &mut else_state);
                else_exits = stmt_terminates(ei, false);
            }
            *state = join_if_arms(
                IfArm {
                    state: then_state,
                    leaves_function: block_terminates(&i.then_block, false),
                },
                IfArm {
                    state: else_state,
                    leaves_function: else_exits,
                },
            );
        }
        HirStmtKind::While(w) => {
            walk_expr(t, &w.condition, state);
            walk_loop_body_fixpoint(t, &w.body, state);
        }
        HirStmtKind::DoWhile(dw) => {
            walk_loop_body_fixpoint(t, &dw.body, state);
            walk_expr(t, &dw.condition, state);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(init) = &fl.init {
                walk_stmt(t, init, state);
            }
            if let Some(c) = &fl.condition {
                walk_expr(t, c, state);
            }
            if let Some(u) = &fl.update {
                walk_expr(t, u, state);
            }
            walk_loop_body_fixpoint(t, &fl.body, state);
        }
        HirStmtKind::ForOf(fo) => {
            walk_expr(t, &fo.iterable, state);
            walk_loop_body_fixpoint(t, &fo.body, state);
        }
        HirStmtKind::Block(b) => walk_block(t, b, state),
        // Idiom-rewritten loops walk their constituent expressions
        // exactly the way the original `for-of` arms do — there's no
        // induction binding to observe, only the receivers / range /
        // value sub-expressions.
        HirStmtKind::ArrayFill(af) => {
            walk_expr(t, &af.dst, state);
            walk_expr(t, &af.range.lo, state);
            walk_expr(t, &af.range.hi, state);
            walk_expr(t, &af.value, state);
        }
        HirStmtKind::ArrayCopy(ac) => {
            walk_expr(t, &ac.dst, state);
            walk_expr(t, &ac.src, state);
            walk_expr(t, &ac.range.lo, state);
            walk_expr(t, &ac.range.hi, state);
        }
        HirStmtKind::ArrayMove(am) => {
            walk_expr(t, &am.dst, state);
            walk_expr(t, &am.src, state);
            walk_expr(t, &am.range.lo, state);
            walk_expr(t, &am.range.hi, state);
        }

        // ── Exception / concurrency / cleanup flow ────────────────
        // Each arm below descends into its operand / body so consume
        // diagnostics surface on these paths. The state-flow semantics
        // are best-effort:
        //   - Throw: walks operand; reads after the throw stay in
        //     the same state (a meaningful "post-throw unreachable"
        //     model would need a richer lattice).
        //   - TryCatch: walks try-block + every catch arm from the
        //     entry state and meets the post-arm states, the same
        //     branch-merge shape used for If.
        //   - TryResources: walks the resource init exprs, then the
        //     body sequentially (resources stay live for the body),
        //     then forgets the resource + body locals so a consume
        //     inside the construct cannot smear past it (notably
        //     across loop iterations).
        //   - Synchronized: walks the lock expression and the body,
        //     then forgets the body locals for the same reason.
        //   - SuperCall: walks every argument.
        //   - Defer: walked on a cloned state, result discarded —
        //     `defer` fires at scope exit, so consumes inside it
        //     must not leak into the rest of the enclosing block.
        HirStmtKind::Break | HirStmtKind::Continue => {} // no binding observed
        HirStmtKind::Throw(thr) => walk_expr(t, &thr.value, state),
        HirStmtKind::TryCatch(tc) => {
            let entry = state.clone();
            let mut try_state = entry.clone();
            walk_scoped_block(t, &tc.try_block, &mut try_state);
            let mut posts: Vec<State> = vec![try_state];
            for c in &tc.catches {
                let mut catch_state = entry.clone();
                walk_scoped_block(t, &c.body, &mut catch_state);
                posts.push(catch_state);
            }
            let mut merged = meet_all(posts).expect("posts is seeded with try_state, never empty");
            // `finally` runs on every exit path — walk it on the merged
            // post-try/catch state, then forget its own locals so they
            // don't leak past the construct.
            if let Some(fb) = &tc.finally_block {
                walk_scoped_block(t, fb, &mut merged);
            }
            *state = merged;
        }
        HirStmtKind::TryResources(tr) => {
            for r in &tr.resources {
                walk_expr(t, &r.init, state);
            }
            walk_block(t, &tr.body, state);
            // Resource locals are bound by `HirResourceDecl`, not by a
            // `VariableDecl` inside the body, so `collect_block_locals`
            // misses them — seed the list from `tr.resources` first.
            let mut locals: Vec<u32> = tr.resources.iter().map(|r| r.local.0).collect();
            collect_block_locals(&tr.body, &mut locals);
            state.forget_local_keys(&locals);
        }
        HirStmtKind::Synchronized(s) => {
            if let Some(lock) = &s.lock {
                walk_expr(t, lock, state);
            }
            walk_scoped_block(t, &s.body, state);
        }
        HirStmtKind::SuperCall(sc) => {
            for a in &sc.args {
                walk_expr(t, a, state);
            }
        }
        HirStmtKind::Defer(inner) => {
            // `defer stmt;` does not affect the current scope's
            // state at the registration point ; its consume / borrow
            // / refcount transitions apply at scope exit. Stash a
            // clone of the inner statement on the current frame ;
            // `walk_block` drains the frame LIFO and walks each
            // deferred body on the post-scope state.
            if let Some(frame) = t.deferred_frames.last_mut() {
                frame.push((**inner).clone());
            }
        }
        HirStmtKind::NestedItem(_) => {} // hoisted to top-level by sema
        // Cleanup-pass-inserted statements : they release a binding
        // the ownership walker already classified, so the walk is a
        // no-op on the lattice. The release happens after the
        // ownership check, so an alias still readable past the
        // cleanup would already have been flagged earlier on a
        // direct read.
        HirStmtKind::FreeArray { ptr, .. }
        | HirStmtKind::StringFree(ptr)
        | HirStmtKind::MutexDestroy(ptr) => walk_expr(t, ptr, state),
        HirStmtKind::CloseStdlibHandle { handle, .. } => walk_expr(t, handle, state),
        // Compiler-inserted before a mutator store; the reclaimed slot is a
        // field the instance owns, so this is a no-op on the caller lattice —
        // walk `place` for consume diagnostics on its index sub-expressions.
        HirStmtKind::ReclaimSlot { place, .. } => walk_expr(t, place, state),
        HirStmtKind::StackDtor { ptr, .. } => walk_expr(t, ptr, state),
        HirStmtKind::DropOwnedObject { ptr, .. } => walk_expr(t, ptr, state),
        // Compiler-inserted after this pass; carries a LocalId, no expr.
        HirStmtKind::DropEnumPayload { .. } => {}
        HirStmtKind::DropClosureEnv { .. } => {}
        HirStmtKind::DropArray { ptr, .. } => walk_expr(t, ptr, state),
        HirStmtKind::Error => {} // sema diagnostic already emitted
    }
}

/// One arm of an `if`: the state it ends in, and whether it ends by leaving
/// the function (`return` / `throw`).
struct IfArm {
    state: State,
    leaves_function: bool,
}

/// The state the statement after an `if` reads.
///
/// An arm that leaves the function is not a path to that statement, so what
/// it did to a binding is not met in. Folding it in anyway is how
///
/// ```text
/// if (c) { return take(xs); }
/// return take(xs);
/// ```
///
/// — both arms consuming, both returning — reached the second `take` with
/// `xs` in `MaybeConsumed` and refused a program in which no path reads a
/// consumed binding.
///
/// Only `return` / `throw` count. A `break` arm does not reach the statement
/// after the `if` either, but it does reach the loop exit, and dropping it
/// there would lose a consumption the code past the loop must still see.
///
/// Relaxing only: dropping a terminating arm from the join can remove a
/// diagnostic, never raise one. Where both arms leave, the statement after is
/// unreachable and the meet is as good an answer as any.
fn join_if_arms(then_arm: IfArm, else_arm: IfArm) -> State {
    match (then_arm.leaves_function, else_arm.leaves_function) {
        (true, false) => else_arm.state,
        (false, true) => then_arm.state,
        (false, false) | (true, true) => then_arm.state.meet(&else_arm.state),
    }
}

/// A `free(p)` on a parameter is a release, and a release is a right the
/// callee has only when the binding was **transferred** to it.
///
/// The asymmetry is what makes this worth a diagnostic rather than a
/// conservative rule: a borrowed parameter's buffer is still owned by the
/// caller, whose own teardown releases it at scope exit. The callee's `free`
/// therefore does not leak — it double-frees, and the caller has no way to
/// learn it happened. `own p : T[]` is the spelling that both grants the
/// right and suppresses the caller's teardown, so the fix is one keyword.
fn reject_free_of_borrowed_param(t: &mut Tracker<'_>, key: BindingKey, span: Span) {
    let BindingKey::Param(id) = key else { return };
    let Some(p) = t.params.iter().find(|p| p.id.0 == id) else {
        return;
    };
    if p.ownership == OwnershipKind::Owned {
        return;
    }
    t.errors
        .push(SemanticError::free_of_borrowed_param(&p.name, span));
}

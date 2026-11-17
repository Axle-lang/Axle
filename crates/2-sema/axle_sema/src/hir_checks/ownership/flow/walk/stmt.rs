//! Statement-level walker for the ownership lattice.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir::query::control_flow::TailExpression;
use axle_hir::{HirExpr, HirExprKind, HirStmt, HirStmtKind};

use super::branches::{walk_loop_fixpoint, LoopCycle};
use super::expr::walk_expr;
use super::{meet_all, walk_block, walk_protected_block, walk_scoped_block};
use crate::error::SemanticError;
use crate::hir_checks::ownership::flow::dependents;
use crate::hir_checks::ownership::flow::diagnostics::{
    element_key_of, element_root_of, field_path_of, key_of,
};
use crate::hir_checks::ownership::flow::state::{BindingKey, BindingState, State};
use crate::hir_checks::ownership::flow::tracker::Tracker;
use crate::hir_checks::ownership::flow::transfers::charge_scrutinee_owned_binder;

/// Statement-level walker.
///
/// Match is **exhaustive by construction** — adding a new
/// [`HirStmtKind`] variant must trigger a compile error here so the
/// invariant stays load-bearing: every HIR walker rides `HirVisit`, and no
/// hand-rolled match cascade decides what to skip.
///
/// The minimal-tracker policy is **read-only on bindings**: any
/// statement variant that doesn't write a `BindingState` keeps the
/// shape `=> {}` with a justification grouped at the bottom. A new variant
/// introducing ownership-relevant edges must be wired here, not silently fall
/// through.
///
/// State flow is best-effort on the cleanup arms: a throw keeps the
/// pre-throw state (modelling "unreachable after" would need a richer
/// lattice), and the constructs that bind their own locals — try-resources,
/// synchronized, the `catch` temp — forget them so a consume inside cannot
/// smear past the construct across loop iterations. A `catch` is not
/// best-effort: it starts from the join of the states at its `try`'s raising
/// sites, because that is the set of points it can be entered from.
pub(super) fn walk_stmt(t: &mut Tracker<'_>, stmt: &HirStmt, state: &mut State) {
    match &stmt.kind {
        HirStmtKind::VariableDecl(v) => {
            if let Some(init) = &v.init {
                walk_expr(t, init, state);
            }
            state.set(BindingKey::Local(v.local.0), BindingState::LiveOwned);
            dependents::rebind(t, BindingKey::Local(v.local.0), v.init.as_ref(), state);
        }
        HirStmtKind::Expression(e) => walk_expr(t, e, state),
        HirStmtKind::Return(Some(e)) => {
            walk_expr(t, e, state);
            reject_escaping_binder(t, e, stmt.span, state);
            t.leave_function(state);
            state.leave_path();
        }
        HirStmtKind::Return(None) => {
            t.leave_function(state);
            state.leave_path();
        }
        HirStmtKind::Free(target) => {
            walk_expr(t, target, state);
            charge_release(t, target, stmt.span, state);
        }
        HirStmtKind::If(i) => {
            walk_expr(t, &i.condition, state);
            let mut then_state = state.clone();
            walk_scoped_block(t, &i.then_block, &mut then_state);
            let mut else_state = state.clone();
            let mut else_exits = false;
            if let Some(b) = i.else_block() {
                walk_scoped_block(t, b, &mut else_state);
                else_exits = b.terminates(TailExpression::FallsThrough);
            } else if let Some(ei) = i.else_if() {
                walk_stmt(t, ei, &mut else_state);
                else_exits = ei.terminates(TailExpression::FallsThrough);
            }
            *state = join_if_arms(
                IfArm {
                    state: then_state,
                    leaves_function: i.then_block.terminates(TailExpression::FallsThrough),
                },
                IfArm {
                    state: else_state,
                    leaves_function: else_exits,
                },
            );
        }

        // A loop is its cycle: the test is a node of it, re-walked each turn on
        // the state the body left, so a consume the body performed is read
        // again by the next turn's test.
        HirStmtKind::While(w) => walk_loop_fixpoint(
            t,
            LoopCycle {
                test: Some(&w.condition),
                body: &w.body,
                update: None,
            },
            state,
        ),

        // Modelled header-first, the same loosening `axle_hir_facts::cfg::descent`
        // takes for its dominance queries: the entry path joins the header, so
        // the body is walked from a state the first turn really begins with.
        HirStmtKind::DoWhile(dw) => walk_loop_fixpoint(
            t,
            LoopCycle {
                test: Some(&dw.condition),
                body: &dw.body,
                update: None,
            },
            state,
        ),
        HirStmtKind::ForLoop(fl) => {
            if let Some(init) = &fl.init {
                walk_stmt(t, init, state);
            }

            // `init` runs once, before the header; the update runs at the
            // latch, after the body — so it is part of the cycle, not a
            // prologue.
            walk_loop_fixpoint(
                t,
                LoopCycle {
                    test: fl.condition.as_ref(),
                    body: &fl.body,
                    update: fl.update.as_ref(),
                },
                state,
            );
        }

        // The iterable is the header: it is re-evaluated on every turn, and a
        // transport that hands its elements on is a consume the next turn's
        // evaluation sees.
        HirStmtKind::ForOf(fo) => walk_loop_fixpoint(
            t,
            LoopCycle {
                test: Some(&fo.iterable),
                body: &fo.body,
                update: None,
            },
            state,
        ),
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
        HirStmtKind::Break => t.leave_by_break(state),
        HirStmtKind::Continue => t.leave_by_continue(state),
        HirStmtKind::Throw(thr) => {
            walk_expr(t, &thr.value, state);
            reject_escaping_binder(t, &thr.value, stmt.span, state);

            // A statement that raises by itself is a point a handler around it
            // is entered from, exactly like a call is.
            t.note_raise_site(state);
        }
        HirStmtKind::TryCatch(tc) => {
            let entry = state.clone();
            let mut try_state = entry.clone();
            let raises = walk_protected_block(t, &tc.try_block, &mut try_state);
            let mut posts: Vec<State> = vec![try_state];
            if tc.catches.is_empty() {
                // A bare `try` answers nothing: what it raises still reaches
                // whatever handler encloses it.
                t.note_raise_sites(&raises);
            } else {
                // A handler is entered from any point the protected block can
                // raise, so its entry is the join of the states at those
                // points. A consume the block performed before the raise is
                // therefore visible in the handler instead of reading as live.
                let handler_entry = meet_all(raises.iter().cloned()).unwrap_or(entry);
                for c in &tc.catches {
                    let mut catch_state = handler_entry.clone();
                    walk_scoped_block(t, &c.body, &mut catch_state);
                    posts.push(catch_state);
                }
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
        HirStmtKind::Synchronized(s) => {
            walk_expr(t, &s.lock, state);
            walk_scoped_block(t, &s.body, state);
        }
        HirStmtKind::SuperCall(sc) => {
            for a in &sc.args {
                walk_expr(t, a, state);
            }

            // The base constructor is a call: it can raise, and a `try` around
            // this statement is entered from here.
            t.note_raise_site(state);
        }
        HirStmtKind::Defer(inner) => {
            // `defer stmt;` does not affect the current scope's state at the
            // registration point; its transitions apply at scope exit. Stash a
            // clone on the current frame, which `walk_block` drains LIFO on the
            // post-scope state.
            if let Some(frame) = t.deferred_frames.last_mut() {
                frame.push((**inner).clone());
            }
        }
        HirStmtKind::NestedItem(_) => {} // hoisted to top-level by sema

        // Cleanup-pass-inserted statements release a binding this walker already
        // classified, so they are a no-op on the lattice; the release lands after
        // the ownership check, so an alias still readable past it was already
        // flagged on its direct read.
        HirStmtKind::FreeArray { ptr, .. }
        | HirStmtKind::StringFree(ptr)
        | HirStmtKind::MutexDestroy(ptr) => walk_expr(t, ptr, state),
        HirStmtKind::CloseStdlibHandle { handle, .. } => walk_expr(t, handle, state),
        HirStmtKind::CancelFutureHandle { handle } => walk_expr(t, handle, state),

        // Compiler-inserted before a mutator store; the reclaimed slot is a
        // field the instance owns, so this is a no-op on the caller lattice —
        // walk `place` for consume diagnostics on its index sub-expressions.
        HirStmtKind::ReclaimSlot { place, .. } => walk_expr(t, place, state),
        HirStmtKind::StackDtor { ptr, .. } => walk_expr(t, ptr, state),
        HirStmtKind::DropOwnedObject { ptr, .. } | HirStmtKind::DropTraitObject { ptr, .. } => {
            walk_expr(t, ptr, state)
        }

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

/// A `return` / `throw` whose value **is** a `match` binder hands the
/// scrutinee's payload out of the frame while the scrutinee's own teardown
/// still runs at this exit — the transfer rule, one exit spelling out.
///
/// Asked of the value the exit hands over, peeled through its transparent
/// wrappers, and not of every local the expression reads: `return match s { … }`
/// also names the binder, but it names the scrutinee too, so the enum is kept
/// alive and nothing is released twice.
fn reject_escaping_binder(t: &mut Tracker<'_>, value: &HirExpr, span: Span, state: &mut State) {
    let HirExprKind::Local(id) = &value.peel_transparent().kind else {
        return;
    };
    charge_scrutinee_owned_binder(t, BindingKey::Local(id.0), span, state);
}

/// Charges a `drop target` to the place it releases: the binding itself and
/// the field it aliases, a field of an object, or a slot of an array.
fn charge_release(t: &mut Tracker<'_>, target: &HirExpr, span: Span, state: &mut State) {
    if let Some(key) = target.as_place().and_then(key_of) {
        reject_drop_of_borrowed_param(t, key, span);
        charge_scrutinee_owned_binder(t, key, span, state);
        state.set(key, BindingState::Dropped { at: span });
        end_dependents(t, key, span, state);
        if let BindingKey::Local(id) = key {
            if let Some(place) = t.field_aliases.place_of(id) {
                // A local that holds a field read out of an object releases
                // that field, so the right to do it is the object's.
                if let BindingKey::Field { root, .. } = place {
                    reject_drop_of_borrowed_param(t, root.key(), span);
                }
                state.set(place, BindingState::Dropped { at: span });
            }
        }
    } else if let HirExprKind::Field(field) = &target.peel_transparent().kind {
        // A field is a place with its own liveness: the release is
        // charged to it, and the root's right to release is the root's.
        if let Some(path) = field_path_of(&field.receiver, field.origin, field.index) {
            reject_drop_of_borrowed_param(t, path.root.key(), span);
            state.set(path.place, BindingState::Dropped { at: span });
            for alias in t.field_aliases.locals_of(path.place) {
                state.set(BindingKey::Local(alias), BindingState::Dropped { at: span });
            }
        }
    } else if let HirExprKind::Index(slot) = &target.peel_transparent().kind {
        // A slot belongs to its array: the right to release is the array's
        // whichever slot is named, a variable index included, and a second
        // release of the same constant slot is a double free the lattice can
        // name.
        if let Some(root) = element_root_of(&slot.receiver) {
            reject_drop_of_borrowed_param(t, root.key(), span);
        }
        if let Some(key @ BindingKey::Element { .. }) = element_key_of(slot) {
            state.set(key, BindingState::Dropped { at: span });
        }
    }
}

/// The names that read the storage a `drop` of `owner` released are dead too: a
/// second name for the object (`let b = a;`), a field read out of it
/// (`let b = h.n;`) and the result of a getter that hands either back.
///
/// A parameter among them is a release of storage its caller still owns when it
/// is only lent, as a `drop` of the parameter itself would be.
fn end_dependents(t: &mut Tracker<'_>, owner: BindingKey, span: Span, state: &mut State) {
    for dependent in state.dependents.released_with(owner) {
        if !matches!(
            state.get(dependent),
            Some(BindingState::LiveOwned | BindingState::LiveBorrow)
        ) {
            continue;
        }
        reject_drop_of_borrowed_param(t, dependent, span);
        state.set(dependent, BindingState::Dropped { at: span });
    }
}

/// A `drop p` on a parameter is a release, and a release is a right the
/// callee has only when the binding was **transferred** to it.
///
/// The asymmetry is what makes this worth a diagnostic rather than a
/// conservative rule: a borrowed parameter's buffer is still owned by the
/// caller, whose own teardown releases it at scope exit. The callee's `free`
/// therefore does not leak — it double-frees, and the caller has no way to
/// learn it happened. `own p : T[]` is the spelling that both grants the
/// right and suppresses the caller's teardown, so the fix is one keyword.
fn reject_drop_of_borrowed_param(t: &mut Tracker<'_>, key: BindingKey, span: Span) {
    let BindingKey::Param(id) = key else { return };
    let Some(p) = t.params.iter().find(|p| p.id.0 == id) else {
        return;
    };
    if p.ownership == OwnershipKind::Owned {
        return;
    }
    t.errors
        .push(SemanticError::drop_of_borrowed_param(&p.name, span));
}

/// Source-level tests of the right to release a parameter's storage.
#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::{accepts, refusals};

    /// The same slot release as the refused borrowed parameter, with the
    /// parameter spelled `own`: the callee owns the array, so the release is its.
    const SLOT_RELEASED_FROM_AN_OWNED_PARAMETER: &str = r#"
fn release(own xs : i32[][]) : void {
    drop xs[0];
}

fn main() : i32 {
    let mut a : i32[][] = new i32[][1];
    a[0] = new i32[2];
    release(a);
    return 0;
}
"#;

    /// The refused twin of the program above, kept beside it so a regression
    /// that stops refusing the borrowed spelling fails here too.
    const SLOT_RELEASED_FROM_A_BORROWED_PARAMETER: &str = r#"
fn release(xs : i32[][]) : void {
    drop xs[0];
}

fn main() : i32 {
    let mut a : i32[][] = new i32[][1];
    a[0] = new i32[2];
    release(a);
    return 0;
}
"#;

    #[test]
    fn test_slot_released_from_an_owned_parameter_is_accepted() {
        assert!(
            accepts(SLOT_RELEASED_FROM_AN_OWNED_PARAMETER),
            "{:?}",
            refusals(SLOT_RELEASED_FROM_AN_OWNED_PARAMETER)
        );
    }

    #[test]
    fn test_slot_released_from_a_borrowed_parameter_is_e0514() {
        let codes = refusals(SLOT_RELEASED_FROM_A_BORROWED_PARAMETER);
        assert!(!codes.is_empty(), "the source must be refused");
        assert!(
            codes.iter().all(|code| *code == ErrorCode::E0514),
            "{:?}",
            codes
        );
    }
}

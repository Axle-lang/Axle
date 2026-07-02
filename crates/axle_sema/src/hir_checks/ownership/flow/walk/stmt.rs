//! Statement-level walker for the ownership lattice.

use super::branches::{collect_block_locals, walk_loop_body_fixpoint};
use super::expr::walk_expr;
use super::walk_block;
use crate::hir_checks::ownership::flow::diagnostics::key_of;
use crate::hir_checks::ownership::flow::state::{BindingKey, BindingState, State};
use crate::hir_checks::ownership::flow::tracker::Tracker;
use axle_hir::{HirStmt, HirStmtKind};

/// Statement-level walker.
///
/// Match is **exhaustive by construction** — adding a new
/// `HirStmtKind` variant must trigger a compile error here so the
/// invariant doc'd in `.claude/docs/sema/checks/ownership.md` ("every
/// HIR walker rides `HirVisit`; no hand-rolled match cascades") stays
/// load-bearing.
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
                state.set(key, BindingState::Dropped { at: stmt.span });
            }
        }
        HirStmtKind::If(i) => {
            walk_expr(t, &i.condition, state);
            let mut then_state = state.clone();
            walk_block(t, &i.then_block, &mut then_state);
            let mut then_locals: Vec<u32> = Vec::new();
            collect_block_locals(&i.then_block, &mut then_locals);
            then_state.forget_local_keys(&then_locals);
            let mut else_state = state.clone();
            if let Some(b) = i.else_block() {
                walk_block(t, b, &mut else_state);
                let mut else_locals: Vec<u32> = Vec::new();
                collect_block_locals(b, &mut else_locals);
                else_state.forget_local_keys(&else_locals);
            } else if let Some(ei) = i.else_if() {
                walk_stmt(t, ei, &mut else_state);
            }
            *state = then_state.meet(&else_state);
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
            walk_block(t, &tc.try_block, &mut try_state);
            let mut try_locals: Vec<u32> = Vec::new();
            collect_block_locals(&tc.try_block, &mut try_locals);
            try_state.forget_local_keys(&try_locals);
            let mut merged: State = try_state;
            for c in &tc.catches {
                let mut catch_state = entry.clone();
                walk_block(t, &c.body, &mut catch_state);
                let mut catch_locals: Vec<u32> = Vec::new();
                collect_block_locals(&c.body, &mut catch_locals);
                catch_state.forget_local_keys(&catch_locals);
                merged = merged.meet(&catch_state);
            }
            // `finally` runs on every exit path — walk it on the merged
            // post-try/catch state, then forget its own locals so they
            // don't leak past the construct.
            if let Some(fb) = &tc.finally_block {
                walk_block(t, fb, &mut merged);
                let mut finally_locals: Vec<u32> = Vec::new();
                collect_block_locals(fb, &mut finally_locals);
                merged.forget_local_keys(&finally_locals);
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
            walk_block(t, &s.body, state);
            let mut body_locals: Vec<u32> = Vec::new();
            collect_block_locals(&s.body, &mut body_locals);
            state.forget_local_keys(&body_locals);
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
        // Compiler-inserted before a mutator store; the reclaimed slot is a
        // field the instance owns, so this is a no-op on the caller lattice —
        // walk `place` for consume diagnostics on its index sub-expressions.
        HirStmtKind::ReclaimSlot { place, .. } => walk_expr(t, place, state),
        HirStmtKind::StackDtor { ptr, .. } => walk_expr(t, ptr, state),
        HirStmtKind::DropOwnedObject { ptr, .. } => walk_expr(t, ptr, state),
        // Compiler-inserted after this pass; carries a LocalId, no expr.
        HirStmtKind::DropEnumPayload { .. } => {}
        HirStmtKind::DropArray { ptr, .. } => walk_expr(t, ptr, state),
        HirStmtKind::Error => {} // sema diagnostic already emitted
    }
}

//! Expression-level walker for the ownership lattice.

use super::walk_block;
use crate::hir_checks::ownership::flow::diagnostics::{
    apply_call_consume, apply_lvalue_write, check_readable, key_of,
};
use crate::hir_checks::ownership::flow::state::{BindingKey, BindingState, State};
use crate::hir_checks::ownership::flow::tracker::Tracker;
use axle_hir::{HirExpr, HirExprKind};

pub(super) fn walk_expr(t: &mut Tracker<'_>, expr: &HirExpr, state: &mut State) {
    match &expr.kind {
        HirExprKind::Local(id) => {
            check_readable(t, BindingKey::Local(id.0), expr.span, state);
        }
        HirExprKind::Param(id) => {
            check_readable(t, BindingKey::Param(id.0), expr.span, state);
        }
        HirExprKind::Call(c) => {
            // Walk args first so reads on the args (themselves Local/
            // Param) get checked against the entry state.
            for a in &c.args {
                walk_expr(t, a, state);
            }
            apply_call_consume(t, c, expr.span, state);
        }
        HirExprKind::Assign(a) => {
            walk_expr(t, &a.value, state);
            apply_lvalue_write(&a.target, state);
        }
        HirExprKind::Compound(c) => {
            walk_expr(t, &c.value, state);
            // Compound is a read-then-write of the same target — keep
            // it readable.
            apply_lvalue_write(&c.target, state);
        }
        HirExprKind::IncDec(d) => {
            apply_lvalue_write(&d.target, state);
        }
        HirExprKind::RefcountInc { inner, .. } => {
            walk_expr(t, inner, state);
            if let Some(key) = key_of(inner) {
                *t.retain_counts.entry(key).or_insert(0) += 1;
            }
        }
        HirExprKind::RefcountDec { inner, .. } => {
            walk_expr(t, inner, state);
            if let Some(key) = key_of(inner) {
                *t.release_counts.entry(key).or_insert(0) += 1;
            }
        }
        HirExprKind::ShareOwned(inner) => {
            // `Shared::wrap(own x)` consumes `x` — model the inner
            // read as a normal walk, then transition the binding to
            // `Consumed` so a subsequent read of the same local
            // surfaces the use-after-move diagnostic.
            walk_expr(t, inner, state);
            if let Some(key) = key_of(inner) {
                state.set(key, BindingState::Consumed { at: expr.span });
            }
        }
        HirExprKind::TryUnwrapShared(inner) => {
            // `Shared::try_unwrap(s)` consumes `s`: the speculative
            // `axle_refcount_decrement` IS the drop of this handle's
            // reference. On the unique branch ownership is recovered as
            // `own T`; on the contended branch the reference is released
            // and `None` is returned. Either way the handle is gone, so
            // a later read surfaces use-after-move (E0501) and
            // drop-insertion must not emit a second scope-exit release.
            walk_expr(t, inner, state);
            if let Some(key) = key_of(inner) {
                state.set(key, BindingState::Consumed { at: expr.span });
            }
        }
        // `Shared::downgrade(s)` / `Weak::upgrade(w)` READ their operand
        // without consuming it (the source `Shared` / `Weak` stays live);
        // `WeakDec` is the compiler-inserted scope-exit weak drop. Recurse
        // only — none transitions the binding state.
        HirExprKind::Downgrade(inner)
        | HirExprKind::UpgradeWeak(inner)
        | HirExprKind::WeakDec(inner) => walk_expr(t, inner, state),
        // Recurse through compound shapes by visiting their children.
        HirExprKind::Field(f) => walk_expr(t, &f.receiver, state),
        HirExprKind::SafeField(f) => walk_expr(t, &f.receiver, state),
        HirExprKind::TupleAccess { base, .. } => walk_expr(t, base, state),
        HirExprKind::Index(i) => {
            walk_expr(t, &i.receiver, state);
            walk_expr(t, &i.idx, state);
        }
        HirExprKind::ArithBinary(a) => {
            walk_expr(t, &a.lhs, state);
            walk_expr(t, &a.rhs, state);
        }
        HirExprKind::CmpBinary(c) => {
            walk_expr(t, &c.lhs, state);
            walk_expr(t, &c.rhs, state);
        }
        HirExprKind::LogicBinary(l) => {
            walk_expr(t, &l.lhs, state);
            walk_expr(t, &l.rhs, state);
        }
        HirExprKind::BitBinary(b) => {
            walk_expr(t, &b.lhs, state);
            walk_expr(t, &b.rhs, state);
        }
        HirExprKind::RangeBinary(r) => {
            walk_expr(t, &r.lo, state);
            walk_expr(t, &r.hi, state);
        }
        HirExprKind::Unary(u) => walk_expr(t, &u.operand, state),
        HirExprKind::Cast(c) => walk_expr(t, &c.expr, state),
        HirExprKind::TypeCheck(c) => walk_expr(t, &c.expr, state),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            walk_expr(t, &c.cond, state);
            // Branch-clone — same shape as the if-stmt above.
            let mut then_s = state.clone();
            walk_expr(t, &c.then_expr, &mut then_s);
            let mut else_s = state.clone();
            walk_expr(t, &c.else_expr, &mut else_s);
            *state = then_s.meet(&else_s);
        }

        // ── Recurse-only variants ─────────────────────────────────
        // No binding state changes here, but each carries
        // `HirExpr` children whose reads the tracker must observe
        // (use-after-free / use-after-consume) so it issues
        // E0506 / E0508 in aggregate / pointer / branch / async /
        // match positions. Pure leaves remain `=> {}`. Adding a
        // new variant below must be a deliberate decision: leaf
        // or recurse — never silent fall-through.
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                walk_expr(t, p, state);
            }
        }
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in &a.args {
                walk_expr(t, arg, state);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &a.args {
                walk_expr(t, arg, state);
            }
        }
        HirExprKind::MallocArray(m) => walk_expr(t, &m.count, state),
        HirExprKind::StructInit(s) => {
            for f in &s.fields {
                walk_expr(t, &f.value, state);
            }
        }
        HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
            for x in xs {
                walk_expr(t, x, state);
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => walk_expr(t, value, state),
        HirExprKind::Block(b) => walk_block(t, b, state),
        HirExprKind::Match(m) => {
            walk_expr(t, &m.scrutinee, state);
            // Branch-clone per arm and meet the post-states so a
            // consume in one arm is widened to MaybeConsumed
            // across the merge — same shape as If / Ternary.
            let mut merged: Option<State> = None;
            for arm in &m.arms {
                let mut arm_state = state.clone();
                if let Some(g) = &arm.guard {
                    walk_expr(t, g, &mut arm_state);
                }
                walk_expr(t, &arm.body, &mut arm_state);
                merged = Some(match merged {
                    None => arm_state,
                    Some(prev) => prev.meet(&arm_state),
                });
            }
            if let Some(out) = merged {
                *state = out;
            }
        }
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => walk_expr(t, inner, state),
        HirExprKind::Spawn(inner) => walk_expr(t, inner, state),
        HirExprKind::AsyncBlock(b) => walk_block(t, b, state),
        HirExprKind::Await(a) => walk_expr(t, &a.future, state),
        HirExprKind::TaskIsAlive(task) => walk_expr(t, task, state),
        HirExprKind::FutureIsDone(fut) => walk_expr(t, fut, state),
        HirExprKind::AwaitTimeout(at) => {
            walk_expr(t, &at.future, state);
            walk_expr(t, &at.millis, state);
        }
        HirExprKind::CoroCreate(cc) => {
            for a in &cc.args {
                walk_expr(t, a, state);
            }
        }
        // A variant constructor reads each payload operand into the enum
        // value. Stage-2 payloads are non-owning (sema gates owning fields),
        // so walking the operands for readability is the full obligation.
        HirExprKind::EnumCtor { payload, .. } => {
            for a in payload {
                walk_expr(t, a, state);
            }
        }

        // ── Pure leaves ────────────────────────────────────────────
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral => {}
        HirExprKind::Global(_) | HirExprKind::This | HirExprKind::ScopedPath { .. } => {}
        HirExprKind::Lambda(_) => {} // captures live on HirProgram.lambdas, walked separately
        HirExprKind::NullCoalesce(nc) => {
            // Short-circuit: rhs only runs when lhs == null. Clone-
            // and-meet so a consume on the rhs branch doesn't
            // pollute the lhs-succeeded path — same shape as `If` /
            // `Ternary` / `Match` above.
            walk_expr(t, &nc.lhs, state);
            let mut rhs_state = state.clone();
            walk_expr(t, &nc.rhs, &mut rhs_state);
            *state = state.meet(&rhs_state);
        }
        HirExprKind::Error => {} // sema diagnostic already emitted
    }
}

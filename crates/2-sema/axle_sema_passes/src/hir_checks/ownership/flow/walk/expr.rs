//! Expression-level walker for the ownership lattice.

use axle_hir::expr::{Binding, HirArraySegment, HirExpr, HirExprKind, HirLValue};

use axle_sema_facts::cfg::unwind;

use super::{meet_all, walk_block, walk_branch_body};
use crate::hir_checks::ownership::flow::dependents;
use crate::hir_checks::ownership::flow::diagnostics::{
    apply_lvalue_write, check_field_readable, check_readable, element_key_of, element_root_of,
    key_of,
};
use crate::hir_checks::ownership::flow::gifts::{
    end_other_names, reject_second_gift, Gift, NewOwner,
};
use crate::hir_checks::ownership::flow::state::{BindingKey, BindingState, State};
use crate::hir_checks::ownership::flow::tracker::Tracker;
use crate::hir_checks::ownership::flow::transfers::{
    apply_call_consume, apply_constructor_consume, apply_store_consume,
    charge_scrutinee_owned_binder, note_scrutinee_payload_move,
};
use crate::hir_checks::ownership::flow::transition_right::TransitionRight;

/// `share x` moves the object into a counted block: `x` and every other name of
/// it read the block it left.
fn share_binding(t: &mut Tracker<'_>, key: BindingKey, gift: Gift, state: &mut State) {
    if reject_second_gift(t, key, gift, state)
        || charge_scrutinee_owned_binder(t, key, gift.at, state)
    {
        return;
    }
    state.set(key, BindingState::Consumed { at: gift.at });
    end_other_names(t, key, gift, state);
}

/// Project an assignment, compound or inc-dec lvalue **root** to the binding key
/// it writes. A `Local` / `Param` target is also the read half of a
/// read-modify-write (`x += y`, `x++`); a `Field` / `Index` / `Deref`
/// target mutates an already-live binding through a pointer, so it
/// carries no single tracked binding to check for readability here.
fn rmw_target_key(lv: &HirLValue) -> Option<BindingKey> {
    Binding::stored_by(lv).map(BindingKey::of_root)
}

pub(super) fn walk_expr(t: &mut Tracker<'_>, expr: &HirExpr, state: &mut State) {
    match &expr.kind {
        // Addresses a place and consumes the address on the spot: nothing is
        // moved, nothing is read out, and no binding changes hands. The child
        // is walked below with everything else.
        HirExprKind::Prefetch(_) => {}
        HirExprKind::Local(id) => {
            check_readable(t, BindingKey::Local(*id), expr.span, state);
        }
        HirExprKind::Param(id) => {
            check_readable(t, BindingKey::Param(*id), expr.span, state);
        }
        HirExprKind::Call(c) => {
            // Walk args first so reads on the args (themselves Local/
            // Param) get checked against the entry state.
            for a in &c.args {
                walk_expr(t, a, state);
            }
            apply_call_consume(t, c, &expr.ty, expr.span, state);
            t.release_element_views(c, expr.span, state);
            // An object passed whole (a receiver is the first argument) may be
            // refilled by the callee, so what was released by hand inside it is
            // no longer known to be gone. The side that errs is a missed
            // diagnostic, never a refused program.
            for a in &c.args {
                if let Some(root) = element_root_of(a) {
                    state.forget_dropped_places(root);
                }
            }
        }
        HirExprKind::Assign(a) => {
            walk_expr(t, &a.value, state);
            apply_store_consume(t, &a.target, &a.value, expr.span, state);
            apply_lvalue_write(&a.target, state);
            if let Some(binding) = rmw_target_key(&a.target) {
                dependents::rebind(t, binding, Some(&*a.value), state);
            }
        }
        HirExprKind::Compound(c) => {
            walk_expr(t, &c.value, state);
            // Compound is a read-then-write of the same target: the read
            // half must observe a use-after-free / use-after-consume
            // before the write restores liveness, so check the target
            // binding's readability first.
            if let Some(key) = rmw_target_key(&c.target) {
                check_readable(t, key, expr.span, state);
            }
            apply_lvalue_write(&c.target, state);
        }
        HirExprKind::IncDec(d) => {
            // `x++` / `--x` read-modify-write `x`: the read half can hit
            // a consumed / dropped binding, so check readability before
            // the write restores liveness.
            if let Some(key) = rmw_target_key(&d.target) {
                check_readable(t, key, expr.span, state);
            }
            apply_lvalue_write(&d.target, state);
        }
        // Inserted after this walk runs, so a node seen here comes from a
        // synthesised body; nothing about the binding changes.
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            walk_expr(t, inner, state);
        }
        HirExprKind::ShareOwned(inner) => {
            // `share x` consumes `x`: walk the inner read, then transition the
            // binding to `Consumed` so a later read surfaces the use-after-move
            // diagnostic. A refused operand was never the function's to give,
            // so its binding is left as it was: one misuse, one diagnostic.
            walk_expr(t, inner, state);
            match TransitionRight::for_share(t, inner, state) {
                TransitionRight::Refused => {}
                TransitionRight::Held => {
                    if let Some(key) = inner.as_place().and_then(key_of) {
                        let gift = Gift {
                            at: expr.span,
                            value: inner.span,
                            new_owner: NewOwner::Releases,
                        };
                        share_binding(t, key, gift, state);
                    }
                }
            }
        }
        HirExprKind::TryUnwrapShared(u) => {
            let inner = &u.inner;
            // `unshare s` consumes `s`: the speculative
            // `axle_refcount_decrement` IS the drop of this handle's
            // reference. On the unique branch ownership is recovered as
            // `own T`; on the contended branch the reference is released
            // and `None` is returned. Either way the handle is gone, so
            // a later read surfaces use-after-move (E0501) and
            // drop-insertion must not emit a second scope-exit release. A
            // refused operand held a reference that was not the function's to
            // release, so its binding is left as it was.
            walk_expr(t, inner, state);
            match TransitionRight::for_unshare(t, inner, state) {
                TransitionRight::Refused => {}
                TransitionRight::Held => {
                    if let Some(key) = inner.as_place().and_then(key_of) {
                        if !charge_scrutinee_owned_binder(t, key, expr.span, state) {
                            state.set(key, BindingState::Consumed { at: expr.span });
                        }
                    }
                }
            }
        }
        // `downgrade s` / `upgrade w` READ their operand
        // without consuming it (the source `Shared` / `Weak` stays live);
        // `WeakDec` is the compiler-inserted scope-exit weak drop. Recurse
        // only — none transitions the binding state.
        HirExprKind::Downgrade(inner)
        | HirExprKind::UpgradeWeak(inner)
        | HirExprKind::WeakDec(inner) => walk_expr(t, inner, state),
        // Recurse through compound shapes by visiting their children, and
        // check the field itself: a read of a field whose value was handed on
        // is a read of a place that is gone, reported by the field's name
        // rather than by the object it was read from.
        HirExprKind::Field(f) => {
            walk_expr(t, &f.receiver, state);
            check_field_readable(t, f, expr.span, state);
        }
        HirExprKind::SafeField(f) => {
            walk_expr(t, &f.receiver, state);
            check_field_readable(t, f, expr.span, state);
        }
        HirExprKind::TupleAccess { base, .. } => walk_expr(t, base, state),
        HirExprKind::Index(i) => {
            walk_expr(t, &i.receiver, state);
            walk_expr(t, &i.idx, state);
            // A slot released by hand is a place with nothing in it.
            if let Some(key) = element_key_of(i) {
                check_readable(t, key, expr.span, state);
            }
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
        HirExprKind::Ternary(c) => {
            walk_expr(t, &c.cond, state);
            // Branch-clone — same shape and arm-local hygiene as the
            // if-stmt above (`walk_branch_body` forgets each arm's own
            // block locals before the meet).
            let mut then_s = state.clone();
            walk_branch_body(t, &c.then_expr, &mut then_s);
            let mut else_s = state.clone();
            walk_branch_body(t, &c.else_expr, &mut else_s);
            *state = then_s.meet(&else_s);
        }

        // ── Recurse-only variants ─────────────────────────────────
        // No state change, but each carries `HirExpr` children whose reads
        // the tracker must observe; a new variant is a deliberate
        // leaf-or-recurse choice, never a silent fall-through.
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                walk_expr(t, p, state);
            }
        }
        // `new T(args)` runs a constructor without being a `Call`, so the
        // transfer its parameters perform has to be applied here. Walking the
        // args first keeps a read of an already-dead binding reported at the
        // read, not at the allocation that follows it.
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in &a.args {
                walk_expr(t, arg, state);
            }
            let args = t.facts.allocation_ctor_args(expr);
            apply_constructor_consume(t, args, expr.span, state);
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &a.args {
                walk_expr(t, arg, state);
            }
            let args = t.facts.allocation_ctor_args(expr);
            apply_constructor_consume(t, args, expr.span, state);
        }
        HirExprKind::NewArray(m) => walk_expr(t, &m.count, state),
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
        HirExprKind::HeapArrayInit { elements, .. } => {
            for x in elements {
                walk_expr(t, x, state);
            }
        }
        HirExprKind::ArrayConcat { segments, .. } => {
            for seg in segments {
                match seg {
                    HirArraySegment::One(e) | HirArraySegment::Spread(e) => walk_expr(t, e, state),
                }
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => walk_expr(t, value, state),
        HirExprKind::Block(b) => walk_block(t, b, state),
        HirExprKind::Match(m) => {
            walk_expr(t, &m.scrutinee, state);
            // Branch-clone per arm and meet the post-states so a
            // consume in one arm is widened to MaybeConsumed
            // across the merge — same shape and arm-local hygiene as
            // If / Ternary.
            let posts: Vec<State> = m
                .arms
                .iter()
                .map(|arm| {
                    let mut arm_state = state.clone();
                    if let Some(g) = &arm.guard {
                        walk_expr(t, g, &mut arm_state);
                    }
                    walk_branch_body(t, &arm.body, &mut arm_state);
                    arm_state
                })
                .collect();
            if let Some(out) = meet_all(posts) {
                *state = out;
            }
            // A moving arm has taken the scrutinee's payload out of its union
            // slot: every later read of the local must be refused.
            note_scrutinee_payload_move(t, m, expr.span, state);
        }
        HirExprKind::MatchType(m) => {
            // Mutually-exclusive type branches (only one survives
            // instantiation); meet the post-states like `Match`, but the
            // discriminant is a type so there is no scrutinee or guard.
            let posts: Vec<State> = m
                .arms
                .iter()
                .map(|arm| {
                    let mut arm_state = state.clone();
                    walk_branch_body(t, &arm.body, &mut arm_state);
                    arm_state
                })
                .collect();
            if let Some(out) = meet_all(posts) {
                *state = out;
            }
        }
        HirExprKind::ArrayLen(l) => walk_expr(t, &l.receiver, state),
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => walk_expr(t, inner, state),
        HirExprKind::Spawn(spawn) => {
            walk_expr(t, &spawn.call, state);
            // A launch that gives an argument up keeps it past the caller's
            // frame; a binder handed over that way is the same second owner a
            // call would create, and the enum's teardown still runs here.
            for (index, arg) in spawn.launch_args().iter().enumerate() {
                if !spawn.arg_handover(index).frame_gives_up() {
                    continue;
                }
                if let Some(key) = arg.as_place().and_then(key_of) {
                    charge_scrutinee_owned_binder(t, key, expr.span, state);
                }
            }
        }
        HirExprKind::Await(a) => walk_expr(t, &a.future, state),
        HirExprKind::HandleIsDone(wait) => {
            walk_expr(t, &wait.handle, state);
            if let Some(deadline) = &wait.deadline {
                walk_expr(t, deadline, state);
            }
        }
        HirExprKind::HandleIsAlive(handle) => walk_expr(t, handle, state),
        HirExprKind::AwaitTimeout(at) => {
            walk_expr(t, &at.future, state);
            walk_expr(t, &at.deadline, state);
        }
        HirExprKind::JoinCreate(jc) => {
            walk_expr(t, &jc.futures, state);
        }
        HirExprKind::CoroCreate(cc) => {
            for a in &cc.args {
                walk_expr(t, a, state);
            }
        }
        // A variant constructor reads each payload operand into the enum value.
        // Walking the operands for readability is the whole obligation: an owning
        // payload is balanced by the compiler's own teardown (the scope-exit
        // `DropEnumPayload`, inserted after this check), so the constructor
        // consumes nothing and moves no reference count this tracker accounts for.
        HirExprKind::EnumCtor { payload, .. } => {
            for a in payload {
                walk_expr(t, a, state);
            }
        }

        // ── Pure leaves ────────────────────────────────────────────
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral => {}
        HirExprKind::Global(_) | HirExprKind::SelfExpr | HirExprKind::ScopedPath { .. } => {}
        HirExprKind::FnValue(_) => {} // a function value moves nothing
        HirExprKind::Closure(_) => {} // captures live on the env struct, walked separately
        HirExprKind::EnvCapture(_) => {} // a read of an env-captured slot moves nothing
        HirExprKind::NullCoalesce(nc) => {
            // Short-circuit: rhs only runs when lhs == null. Clone-
            // and-meet so a consume on the rhs branch doesn't
            // pollute the lhs-succeeded path — same shape as `If` /
            // `Ternary` / `Match` above.
            walk_expr(t, &nc.lhs, state);
            let mut rhs_state = state.clone();
            walk_branch_body(t, &nc.rhs, &mut rhs_state);
            *state = state.meet(&rhs_state);
        }
        HirExprKind::Error => {} // sema diagnostic already emitted
    }
    if unwind::raises_into_a_handler(t.program, t.facts, expr) {
        t.note_raise_site(state);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::SlotClass;

    use axle_hir::expr::{HirCompoundExpr, HirExpr, HirExprKind, HirIncDecExpr, HirLValue};
    use axle_hir::program::{HirLocal, HirProgram};
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use crate::error::ErrorCode;
    use crate::hir_checks::ownership::flow::run;
    use crate::hir_checks::test_support::fn_with_locals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn one_local(id: u32) -> Vec<HirLocal> {
        vec![HirLocal {
            id: LocalId::new(id),
            name: "x".into(),
            ty: HirType::I32,
            span: sp(),
            slot_class: SlotClass::default(),
            owns_ffi_string: false,
            static_buf_count: None,
            load_nonnull: false,
            ..Default::default()
        }]
    }

    #[test]
    fn test_walk_expr_compound_read_after_free_emits_e0506() {
        // `drop x; x += 1;` — the read half of the read-modify-write
        // must observe the dropped binding before the write restores it.
        let compound = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Compound(HirCompoundExpr {
                exactness: Default::default(),
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(int(1)),
            }),
        );
        let stmts = vec![
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(compound), sp()),
        ];
        let f = fn_with_locals(stmts, one_local(0));
        let errors = run(&HirProgram::new(), &f);
        let e0506 = errors.iter().filter(|e| e.code == ErrorCode::E0506).count();
        assert_eq!(e0506, 1, "expected one E0506, got: {:?}", errors);
    }

    #[test]
    fn test_walk_expr_incdec_read_after_free_emits_e0506() {
        // `drop x; x++;` — the inc-dec read half must surface E0506.
        let incdec = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IncDec(HirIncDecExpr {
                exactness: Default::default(),
                target: HirLValue::Local(LocalId::new(0)),
                op: IncDecOp::PostInc,
            }),
        );
        let stmts = vec![
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(incdec), sp()),
        ];
        let f = fn_with_locals(stmts, one_local(0));
        let errors = run(&HirProgram::new(), &f);
        let e0506 = errors.iter().filter(|e| e.code == ErrorCode::E0506).count();
        assert_eq!(e0506, 1, "expected one E0506, got: {:?}", errors);
    }

    #[test]
    fn test_walk_expr_compound_without_prior_free_is_clean() {
        // `x += 1;` on a live binding must not flag anything — the
        // readability check only fires on a consumed / dropped slot.
        let compound = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Compound(HirCompoundExpr {
                exactness: Default::default(),
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(int(1)),
            }),
        );
        let stmts = vec![HirStmt::new(HirStmtKind::Expression(compound), sp())];
        let f = fn_with_locals(stmts, one_local(0));
        let errors = run(&HirProgram::new(), &f);
        assert!(errors.is_empty(), "{:?}", errors);
    }
}

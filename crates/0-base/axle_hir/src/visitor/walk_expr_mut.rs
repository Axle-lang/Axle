//! Exhaustive expression walker of [`super::visit_mut::HirVisitMut`]: one arm per `HirExprKind`, no wildcard.

use crate::expr::{HirCallTarget, HirExpr, HirExprKind};

use super::visit_mut::HirVisitMut;

pub fn walk_hir_expr_mut<V: HirVisitMut + ?Sized>(v: &mut V, expr: &mut HirExpr) {
    match &mut expr.kind {
        // The address is an ordinary place expression and every walker that
        // reads or rewrites places must reach it.
        HirExprKind::Prefetch(inner) => v.visit_expr(inner),
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::SelfExpr
        | HirExprKind::FnValue(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::Error => {}

        HirExprKind::Closure(c) => {
            for capture in &mut c.captures {
                v.visit_capture_source(&mut capture.source);
            }
        }

        HirExprKind::EnumCtor { payload, .. } => {
            for arg in payload {
                v.visit_expr(arg);
            }
        }
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => v.visit_expr(&mut f.receiver),
        HirExprKind::TupleAccess { base, .. } => v.visit_expr(base),
        HirExprKind::Index(i) => {
            v.visit_expr(&mut i.receiver);
            v.visit_expr(&mut i.idx);
        }
        HirExprKind::ArithBinary(b) => {
            v.visit_expr(&mut b.lhs);
            v.visit_expr(&mut b.rhs);
        }
        HirExprKind::CmpBinary(b) => {
            v.visit_expr(&mut b.lhs);
            v.visit_expr(&mut b.rhs);
        }
        HirExprKind::LogicBinary(b) => {
            v.visit_expr(&mut b.lhs);
            v.visit_expr(&mut b.rhs);
        }
        HirExprKind::BitBinary(b) => {
            v.visit_expr(&mut b.lhs);
            v.visit_expr(&mut b.rhs);
        }
        HirExprKind::RangeBinary(r) => {
            v.visit_expr(&mut r.lo);
            v.visit_expr(&mut r.hi);
        }
        HirExprKind::NullCoalesce(nc) => {
            v.visit_expr(&mut nc.lhs);
            v.visit_expr(&mut nc.rhs);
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                v.visit_expr(p);
            }
        }
        HirExprKind::Unary(u) => v.visit_expr(&mut u.operand),
        HirExprKind::Call(c) => {
            v.visit_call_target(&mut c.target);
            // Descend into an indirect call's callee expression (the
            // function value being invoked) so mutating walkers reach it.
            if let HirCallTarget::Indirect(callee) = &mut c.target {
                v.visit_expr(callee);
            }
            for a in c.args.iter_mut() {
                v.visit_expr(a);
            }
        }
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in a.args.iter_mut() {
                v.visit_expr(arg);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in a.args.iter_mut() {
                v.visit_expr(arg);
            }
        }
        HirExprKind::NewArray(m) => {
            v.visit_expr(&mut m.count);
            if let Some(r) = m.supersedes.as_mut() {
                v.visit_expr(&mut r.old);
                v.visit_expr(&mut r.preserved);
            }
        }
        HirExprKind::StructInit(s) => {
            for f in s.fields.iter_mut() {
                v.visit_field_init(f);
            }
        }
        HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
            for e in elems {
                v.visit_expr(e);
            }
        }
        HirExprKind::HeapArrayInit { elements, .. } => {
            for e in elements {
                v.visit_expr(e);
            }
        }
        HirExprKind::ArrayConcat {
            segments,
            strategy: _,
            copy_inc: _,
            atomicity: _,
        } => {
            segments
                .iter_mut()
                .for_each(|s| v.visit_expr(s.inner_mut()));
        }
        HirExprKind::ArrayRepeat {
            value,
            count,
            fill_elision: _,
            strategy: _,
            fill_byte: _,
            headered: _,
            count_proof: _,
            data_init: _,
        } => {
            v.visit_expr(value);
            v.visit_expr(count);
        }
        HirExprKind::Block(b) => v.visit_block(b),
        HirExprKind::Ternary(c) => {
            v.visit_expr(&mut c.cond);
            v.visit_expr(&mut c.then_expr);
            v.visit_expr(&mut c.else_expr);
        }
        HirExprKind::Match(m) => {
            v.visit_expr(&mut m.scrutinee);
            for arm in m.arms.iter_mut() {
                v.visit_match_arm(arm);
            }
        }
        // Scrutinee is a type; only the arm bodies are exprs to descend.
        HirExprKind::MatchType(m) => {
            for arm in m.arms.iter_mut() {
                v.visit_expr(&mut arm.body);
            }
        }
        HirExprKind::Assign(a) => {
            v.visit_lvalue(&mut a.target);
            v.visit_expr(&mut a.value);
        }
        HirExprKind::Compound(c) => {
            v.visit_lvalue(&mut c.target);
            v.visit_expr(&mut c.value);
        }
        HirExprKind::IncDec(d) => v.visit_lvalue(&mut d.target),
        HirExprKind::ArrayLen(l) => v.visit_expr(&mut l.receiver),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::ShareOwned(inner)
        | HirExprKind::Downgrade(inner)
        | HirExprKind::UpgradeWeak(inner)
        | HirExprKind::WeakDec(inner) => v.visit_expr(inner),
        HirExprKind::Spawn(s) => v.visit_expr(&mut s.call),
        HirExprKind::TryUnwrapShared(u) => v.visit_expr(&mut u.inner),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            v.visit_expr(inner)
        }
        HirExprKind::Cast(c) => v.visit_expr(&mut c.expr),
        HirExprKind::TypeCheck(t) => v.visit_expr(&mut t.expr),
        HirExprKind::Await(a) => v.visit_expr(&mut a.future),
        HirExprKind::HandleIsDone(wait) => {
            v.visit_expr(&mut wait.handle);
            if let Some(deadline) = &mut wait.deadline {
                v.visit_expr(deadline);
            }
        }
        HirExprKind::HandleIsAlive(task) => v.visit_expr(task),
        HirExprKind::AwaitTimeout(at) => {
            v.visit_expr(&mut at.future);
            v.visit_expr(&mut at.deadline);
        }
        HirExprKind::CoroCreate(cc) => {
            for a in &mut cc.args {
                v.visit_expr(a);
            }
        }
        HirExprKind::JoinCreate(jc) => {
            v.visit_expr(&mut jc.futures);
        }
    }
}

/// Mutable counterpart of [`super::walk_hir_expr_on_frame`].
pub fn walk_hir_expr_on_frame_mut<V: HirVisitMut + ?Sized>(v: &mut V, expr: &mut HirExpr) {
    let HirExprKind::Spawn(spawn) = &mut expr.kind else {
        return walk_hir_expr_mut(v, expr);
    };
    for arg in spawn.launch_args_mut() {
        v.visit_expr(arg);
    }
}

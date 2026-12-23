//! Exhaustive expression walker of [`super::visit::HirVisit`]: one arm per `HirExprKind`, no wildcard.

use crate::expr::{HirCallTarget, HirExpr, HirExprKind};

use super::visit::HirVisit;

pub fn walk_hir_expr<V: HirVisit + ?Sized>(v: &mut V, expr: &HirExpr) {
    match &expr.kind {
        // The address is an ordinary place expression and every walker that
        // reads or rewrites places must reach it.
        HirExprKind::Prefetch(inner) => v.visit_expr(inner),
        // Leaves.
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
        // A closure is a hoisted-body leaf; its captures are read here.
        HirExprKind::Closure(c) => c
            .captures
            .iter()
            .for_each(|capture| v.visit_capture_source(&capture.source)),
        // Sub-expression holders.
        HirExprKind::EnumCtor { payload, .. } => {
            for arg in payload {
                v.visit_expr(arg);
            }
        }
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => v.visit_expr(&f.receiver),
        HirExprKind::TupleAccess { base, .. } => v.visit_expr(base),
        HirExprKind::Index(i) => {
            v.visit_expr(&i.receiver);
            v.visit_expr(&i.idx);
        }
        HirExprKind::ArithBinary(b) => {
            v.visit_expr(&b.lhs);
            v.visit_expr(&b.rhs);
        }
        HirExprKind::CmpBinary(b) => {
            v.visit_expr(&b.lhs);
            v.visit_expr(&b.rhs);
        }
        HirExprKind::LogicBinary(b) => {
            v.visit_expr(&b.lhs);
            v.visit_expr(&b.rhs);
        }
        HirExprKind::BitBinary(b) => {
            v.visit_expr(&b.lhs);
            v.visit_expr(&b.rhs);
        }
        HirExprKind::RangeBinary(r) => {
            v.visit_expr(&r.lo);
            v.visit_expr(&r.hi);
        }
        HirExprKind::NullCoalesce(nc) => {
            v.visit_expr(&nc.lhs);
            v.visit_expr(&nc.rhs);
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                v.visit_expr(p);
            }
        }
        HirExprKind::Unary(u) => v.visit_expr(&u.operand),
        HirExprKind::Call(c) => {
            v.visit_call_target(&c.target);
            // An indirect call carries its callee as an expression (a
            // function value); descend into it so every walker sees the read.
            if let HirCallTarget::Indirect(callee) = &c.target {
                v.visit_expr(callee);
            }
            for a in &c.args {
                v.visit_expr(a);
            }
        }
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in &a.args {
                v.visit_expr(arg);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &a.args {
                v.visit_expr(arg);
            }
        }
        HirExprKind::NewArray(m) => {
            v.visit_expr(&m.count);
            if let Some(r) = m.supersedes.as_ref() {
                v.visit_expr(&r.old);
                v.visit_expr(&r.preserved);
            }
        }
        HirExprKind::StructInit(s) => {
            for f in &s.fields {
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
            segments.iter().for_each(|s| v.visit_expr(s.inner()));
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
            v.visit_expr(&c.cond);
            v.visit_expr(&c.then_expr);
            v.visit_expr(&c.else_expr);
        }
        HirExprKind::Match(m) => {
            v.visit_expr(&m.scrutinee);
            for arm in &m.arms {
                v.visit_match_arm(arm);
            }
        }
        // The scrutinee is a *type*, not an expression — only the arm
        // bodies are HIR exprs to descend into.
        HirExprKind::MatchType(m) => {
            for arm in &m.arms {
                v.visit_expr(&arm.body);
            }
        }
        HirExprKind::Assign(a) => {
            v.visit_lvalue(&a.target);
            v.visit_expr(&a.value);
        }
        HirExprKind::Compound(c) => {
            v.visit_lvalue(&c.target);
            v.visit_expr(&c.value);
        }
        HirExprKind::IncDec(d) => v.visit_lvalue(&d.target),
        HirExprKind::ArrayLen(l) => v.visit_expr(&l.receiver),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::ShareOwned(inner)
        | HirExprKind::Downgrade(inner)
        | HirExprKind::UpgradeWeak(inner)
        | HirExprKind::WeakDec(inner) => v.visit_expr(inner),
        HirExprKind::Spawn(s) => v.visit_expr(&s.call),
        HirExprKind::TryUnwrapShared(u) => v.visit_expr(&u.inner),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            v.visit_expr(inner)
        }
        HirExprKind::Cast(c) => v.visit_expr(&c.expr),
        HirExprKind::TypeCheck(t) => v.visit_expr(&t.expr),
        HirExprKind::Await(a) => v.visit_expr(&a.future),
        HirExprKind::HandleIsDone(wait) => {
            v.visit_expr(&wait.handle);
            if let Some(deadline) = &wait.deadline {
                v.visit_expr(deadline);
            }
        }
        HirExprKind::HandleIsAlive(task) => v.visit_expr(task),
        HirExprKind::AwaitTimeout(at) => {
            v.visit_expr(&at.future);
            v.visit_expr(&at.deadline);
        }
        HirExprKind::CoroCreate(cc) => {
            for a in &cc.args {
                v.visit_expr(a);
            }
        }
        HirExprKind::JoinCreate(jc) => {
            v.visit_expr(&jc.futures);
        }
    }
}

/// Walk the children of `expr` that run on the frame evaluating it: every child
/// but the call a `spawn` launches, which runs on the frame of its task.
pub fn walk_hir_expr_on_frame<V: HirVisit + ?Sized>(v: &mut V, expr: &HirExpr) {
    let HirExprKind::Spawn(spawn) = &expr.kind else {
        return walk_hir_expr(v, expr);
    };
    for arg in spawn.launch_args() {
        v.visit_expr(arg);
    }
}

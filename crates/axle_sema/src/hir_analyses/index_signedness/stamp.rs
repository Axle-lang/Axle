//! Pass 2 — stamp the precomputed `nonneg` set onto every
//! `HirIndexExpr`, `HirLValue::Index`, and `HirRangeBinary` payload.

use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, IndexSignedness, LocalId,
    RangeSignedness,
};
use std::collections::HashSet;

pub(super) fn stamp_block(block: &mut HirBlock, nonneg: &HashSet<LocalId>) {
    for stmt in block.stmts.iter_mut() {
        stamp_stmt(stmt, nonneg);
    }
    if let Some(tail) = block.result.as_deref_mut() {
        stamp_expr(tail, nonneg);
    }
}

fn stamp_stmt(stmt: &mut HirStmt, nonneg: &HashSet<LocalId>) {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(d) => {
            if let Some(init) = d.init.as_mut() {
                stamp_expr(init, nonneg);
            }
        }
        HirStmtKind::Return(Some(e)) => stamp_expr(e, nonneg),
        HirStmtKind::If(s) => {
            stamp_expr(&mut s.condition, nonneg);
            stamp_block(&mut s.then_block, nonneg);
            if let Some(b) = s.else_block.as_mut() {
                stamp_block(b, nonneg);
            }
            if let Some(elif) = s.else_if.as_deref_mut() {
                stamp_stmt(elif, nonneg);
            }
        }
        HirStmtKind::While(w) => {
            stamp_expr(&mut w.condition, nonneg);
            stamp_block(&mut w.body, nonneg);
        }
        HirStmtKind::DoWhile(d) => {
            stamp_block(&mut d.body, nonneg);
            stamp_expr(&mut d.condition, nonneg);
        }
        HirStmtKind::ForOf(s) => {
            stamp_expr(&mut s.iterable, nonneg);
            stamp_block(&mut s.body, nonneg);
        }
        HirStmtKind::ForIn(s) => {
            stamp_expr(&mut s.iterable, nonneg);
            stamp_block(&mut s.body, nonneg);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(init) = fl.init.as_deref_mut() {
                stamp_stmt(init, nonneg);
            }
            if let Some(c) = fl.condition.as_mut() {
                stamp_expr(c, nonneg);
            }
            if let Some(u) = fl.update.as_mut() {
                stamp_expr(u, nonneg);
            }
            stamp_block(&mut fl.body, nonneg);
        }
        HirStmtKind::Switch(s) => {
            stamp_expr(&mut s.value, nonneg);
            for case in s.cases.iter_mut() {
                stamp_block(&mut case.body, nonneg);
            }
            if let Some(d) = s.default.as_mut() {
                stamp_block(d, nonneg);
            }
        }
        HirStmtKind::Block(b) => stamp_block(b, nonneg),
        HirStmtKind::TryCatch(tc) => {
            stamp_block(&mut tc.try_block, nonneg);
            for c in tc.catches.iter_mut() {
                stamp_block(&mut c.body, nonneg);
            }
        }
        HirStmtKind::Synchronized(s) => stamp_block(&mut s.body, nonneg),
        HirStmtKind::Defer(inner) => stamp_stmt(inner, nonneg),
        HirStmtKind::Expression(e) => stamp_expr(e, nonneg),
        HirStmtKind::Throw(t) => stamp_expr(&mut t.value, nonneg),
        HirStmtKind::Free(e) | HirStmtKind::StringFree(e) | HirStmtKind::MutexDestroy(e) => {
            stamp_expr(e, nonneg);
        }
        HirStmtKind::FreeArray { ptr, .. } => stamp_expr(ptr, nonneg),
        HirStmtKind::StackDtor { ptr, .. } => stamp_expr(ptr, nonneg),
        HirStmtKind::SuperCall(sc) => {
            for a in sc.args.iter_mut() {
                stamp_expr(a, nonneg);
            }
        }
        // No index / range payload to stamp, or no sub-tree this pass
        // descends into. Enumerated explicitly (no wildcard) so a new
        // `HirStmtKind` forces a stamping decision here.
        HirStmtKind::Return(None)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Unset(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

fn stamp_expr(expr: &mut HirExpr, nonneg: &HashSet<LocalId>) {
    match &mut expr.kind {
        HirExprKind::Index(i) => {
            i.idx_signedness = classify_idx(&i.idx, nonneg);
        }
        HirExprKind::RangeBinary(r) => {
            r.signedness = if super::literal_nonneg(&r.lo) && super::literal_nonneg(&r.hi) {
                RangeSignedness::BothNonNeg
            } else {
                RangeSignedness::MixedSigned
            };
        }
        HirExprKind::Assign(a) => stamp_lvalue(&mut a.target, nonneg),
        HirExprKind::Compound(c) => stamp_lvalue(&mut c.target, nonneg),
        HirExprKind::IncDec(d) => stamp_lvalue(&mut d.target, nonneg),
        // Block/Match thread `nonneg` through the inline arms so the
        // closure `walk_children_mut` invokes never tries to recurse
        // into Stmt nodes itself.
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => {
            stamp_block(b, nonneg);
            return;
        }
        HirExprKind::Match(m) => {
            stamp_expr(&mut m.scrutinee, nonneg);
            for arm in m.arms.iter_mut() {
                if let Some(g) = arm.guard.as_mut() {
                    stamp_expr(g, nonneg);
                }
                stamp_expr(&mut arm.body, nonneg);
            }
            return;
        }
        _ => {}
    }
    walk_children_mut(expr, &mut |sub| stamp_expr(sub, nonneg));
}

fn stamp_lvalue(lv: &mut HirLValue, nonneg: &HashSet<LocalId>) {
    if let HirLValue::Index {
        idx,
        idx_signedness,
        ..
    } = lv
    {
        *idx_signedness = classify_idx(idx, nonneg);
    }
}

fn classify_idx(idx: &HirExpr, nonneg: &HashSet<LocalId>) -> IndexSignedness {
    if idx_is_nonneg(idx, nonneg) {
        IndexSignedness::KnownNonNeg
    } else {
        IndexSignedness::Signed
    }
}

/// `true` when `expr` is provably ≥ 0 — a non-negative literal or a
/// local in the `nonneg` set.
fn idx_is_nonneg(expr: &HirExpr, nonneg: &HashSet<LocalId>) -> bool {
    match &expr.kind {
        HirExprKind::IntLiteral(n) => *n >= 0,
        HirExprKind::Local(id) => nonneg.contains(id),
        _ => false,
    }
}

fn walk_children_mut<'a>(e: &'a mut HirExpr, f: &mut dyn FnMut(&'a mut HirExpr)) {
    match &mut e.kind {
        HirExprKind::ArithBinary(b) => {
            f(&mut b.lhs);
            f(&mut b.rhs);
        }
        HirExprKind::CmpBinary(b) => {
            f(&mut b.lhs);
            f(&mut b.rhs);
        }
        HirExprKind::LogicBinary(b) => {
            f(&mut b.lhs);
            f(&mut b.rhs);
        }
        HirExprKind::BitBinary(b) => {
            f(&mut b.lhs);
            f(&mut b.rhs);
        }
        HirExprKind::RangeBinary(r) => {
            f(&mut r.lo);
            f(&mut r.hi);
        }
        HirExprKind::Unary(u) => f(&mut u.operand),
        HirExprKind::Cast(c) => f(&mut c.expr),
        HirExprKind::TypeCheck(t) => f(&mut t.expr),
        HirExprKind::Call(c) => {
            for a in c.args.iter_mut() {
                f(a);
            }
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts.iter_mut() {
                f(p);
            }
        }
        HirExprKind::NullCoalesce(n) => {
            f(&mut n.lhs);
            f(&mut n.rhs);
        }
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            f(&mut c.cond);
            f(&mut c.then_expr);
            f(&mut c.else_expr);
        }
        HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
            for x in elems.iter_mut() {
                f(x);
            }
        }
        HirExprKind::ArrayRepeat { value, count, .. } => {
            f(value);
            f(count);
        }
        HirExprKind::StructInit(s) => {
            for fi in s.fields.iter_mut() {
                f(&mut fi.value);
            }
        }
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) | HirExprKind::Spawn(inner) => {
            f(inner)
        }
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => f(inner),
        HirExprKind::ShareOwned(inner) | HirExprKind::TryUnwrapShared(inner) => f(inner),
        HirExprKind::Await(a) => {
            f(&mut a.future);
            if let Some(t) = a.timeout.as_mut() {
                f(t);
            }
        }
        HirExprKind::Index(i) => {
            f(&mut i.receiver);
            f(&mut i.idx);
        }
        HirExprKind::Field(fd) | HirExprKind::SafeField(fd) => f(&mut fd.receiver),
        HirExprKind::TupleAccess { base, .. } => f(base),
        HirExprKind::Assign(a) => f(&mut a.value),
        HirExprKind::Compound(c) => f(&mut c.value),
        HirExprKind::Block(_) | HirExprKind::AsyncBlock(_) | HirExprKind::Match(_) => {
            // Handled inline in `stamp_expr` — see the early return
            // there.
        }
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in a.args.iter_mut() {
                f(arg);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in a.args.iter_mut() {
                f(arg);
            }
        }
        HirExprKind::MallocArray(m) => f(&mut m.count),
        HirExprKind::IncDec(_)
        | HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::This
        | HirExprKind::Lambda(_)
        | HirExprKind::Error => {}
    }
}

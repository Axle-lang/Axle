//! Random-access detector — moved from
//! `axle_codegen::hir_codegen::loops::auto_hint::random_access`.
//!
//! Identifies loops whose body holds an indexed read `arr[v]` where
//! `v` is a local that is **not** the for-of induction variable.
//! Such loads are likely to miss cache; bumping the unroll factor
//! lets multiple outstanding loads hide DRAM latency.

use std::collections::HashSet;

use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId};

/// `true` when `body` contains an indexed read whose index local
/// differs from the for-of `induction` local.
pub(super) fn has_non_affine_indexed_read(body: &HirBlock, induction: LocalId) -> bool {
    let mut indexed_locals: HashSet<u32> = HashSet::new();
    let mut written_locals: HashSet<u32> = HashSet::new();
    collect_block(body, &mut indexed_locals, &mut written_locals);
    indexed_locals.iter().any(|id| *id != induction.0)
}

fn collect_block(b: &HirBlock, indexed: &mut HashSet<u32>, written: &mut HashSet<u32>) {
    for s in &b.stmts {
        collect_stmt(s, indexed, written);
    }
    if let Some(tail) = &b.result {
        collect_expr(tail, indexed, written);
    }
}

fn collect_stmt(s: &HirStmt, indexed: &mut HashSet<u32>, written: &mut HashSet<u32>) {
    match &s.kind {
        HirStmtKind::Expression(e) => {
            if let HirExprKind::Assign(a) = &e.kind {
                collect_lvalue_write(&a.target, indexed, written);
                collect_expr(&a.value, indexed, written);
                return;
            }
            if let HirExprKind::Compound(c) = &e.kind {
                collect_lvalue_write(&c.target, indexed, written);
                collect_expr(&c.value, indexed, written);
                return;
            }
            if let HirExprKind::IncDec(d) = &e.kind {
                collect_lvalue_write(&d.target, indexed, written);
                return;
            }
            collect_expr(e, indexed, written);
        }
        HirStmtKind::VariableDecl(d) => {
            if let Some(init) = &d.init {
                collect_expr(init, indexed, written);
            }
        }
        HirStmtKind::If(s) => {
            collect_expr(&s.condition, indexed, written);
            collect_block(&s.then_block, indexed, written);
            if let Some(eb) = &s.else_block {
                collect_block(eb, indexed, written);
            }
            if let Some(elif) = &s.else_if {
                collect_stmt(elif, indexed, written);
            }
        }
        HirStmtKind::While(w) => {
            collect_expr(&w.condition, indexed, written);
            collect_block(&w.body, indexed, written);
        }
        HirStmtKind::DoWhile(d) => {
            collect_block(&d.body, indexed, written);
            collect_expr(&d.condition, indexed, written);
        }
        HirStmtKind::ForOf(f) => collect_block(&f.body, indexed, written),
        HirStmtKind::ForIn(f) => collect_block(&f.body, indexed, written),
        HirStmtKind::ForLoop(f) => collect_block(&f.body, indexed, written),
        HirStmtKind::Switch(s) => {
            collect_expr(&s.value, indexed, written);
            for case in &s.cases {
                collect_block(&case.body, indexed, written);
            }
            if let Some(d) = &s.default {
                collect_block(d, indexed, written);
            }
        }
        HirStmtKind::Block(b) => collect_block(b, indexed, written),
        HirStmtKind::Return(Some(e)) => collect_expr(e, indexed, written),
        HirStmtKind::Throw(t) => collect_expr(&t.value, indexed, written),
        HirStmtKind::Free(e) => collect_expr(e, indexed, written),
        // No indexed read this detector tracks, or a sub-tree it does
        // not descend into. Enumerated explicitly (no wildcard) so a
        // new `HirStmtKind` forces a decision here.
        HirStmtKind::Return(None)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Unset(_)
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

fn collect_lvalue_write(lv: &HirLValue, indexed: &mut HashSet<u32>, written: &mut HashSet<u32>) {
    match lv {
        HirLValue::Local(LocalId(id)) => {
            written.insert(*id);
        }
        HirLValue::Index { receiver, idx, .. } => {
            collect_expr(receiver, indexed, written);
            collect_expr(idx, indexed, written);
        }
        HirLValue::Field { receiver, .. } => collect_expr(receiver, indexed, written),
        HirLValue::Deref(e) => collect_expr(e, indexed, written),
        HirLValue::Param(_) | HirLValue::Error => {}
    }
}

fn collect_expr(e: &HirExpr, indexed: &mut HashSet<u32>, written: &mut HashSet<u32>) {
    use axle_hir::HirIndexExpr;
    match &e.kind {
        HirExprKind::Index(HirIndexExpr { receiver, idx, .. }) => {
            if let HirExprKind::Local(LocalId(id)) = &idx.kind {
                indexed.insert(*id);
            }
            collect_expr(receiver, indexed, written);
            collect_expr(idx, indexed, written);
        }
        HirExprKind::Assign(a) => {
            collect_lvalue_write(&a.target, indexed, written);
            collect_expr(&a.value, indexed, written);
        }
        HirExprKind::Compound(c) => {
            collect_lvalue_write(&c.target, indexed, written);
            collect_expr(&c.value, indexed, written);
        }
        HirExprKind::IncDec(d) => collect_lvalue_write(&d.target, indexed, written),
        _ => walk_expr_children(e, &mut |sub| collect_expr(sub, indexed, written)),
    }
}

fn walk_expr_children<'a>(e: &'a HirExpr, f: &mut dyn FnMut(&'a HirExpr)) {
    match &e.kind {
        HirExprKind::Field(fd) | HirExprKind::SafeField(fd) => f(&fd.receiver),
        HirExprKind::ArithBinary(b) => {
            f(&b.lhs);
            f(&b.rhs);
        }
        HirExprKind::CmpBinary(b) => {
            f(&b.lhs);
            f(&b.rhs);
        }
        HirExprKind::LogicBinary(b) => {
            f(&b.lhs);
            f(&b.rhs);
        }
        HirExprKind::BitBinary(b) => {
            f(&b.lhs);
            f(&b.rhs);
        }
        HirExprKind::RangeBinary(r) => {
            f(&r.lo);
            f(&r.hi);
        }
        HirExprKind::Unary(u) => f(&u.operand),
        HirExprKind::Cast(c) => f(&c.expr),
        HirExprKind::TypeCheck(t) => f(&t.expr),
        HirExprKind::Call(c) => {
            for a in &c.args {
                f(a);
            }
        }
        HirExprKind::NullCoalesce(n) => {
            f(&n.lhs);
            f(&n.rhs);
        }
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            f(&c.cond);
            f(&c.then_expr);
            f(&c.else_expr);
        }
        HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
            for x in elems {
                f(x);
            }
        }
        HirExprKind::ArrayRepeat { value, count, .. } => {
            f(value);
            f(count);
        }
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) | HirExprKind::Spawn(inner) => {
            f(inner)
        }
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => f(inner),
        HirExprKind::Await(a) => {
            f(&a.future);
            if let Some(t) = &a.timeout {
                f(t);
            }
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                f(p);
            }
        }
        _ => {}
    }
}

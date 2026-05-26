//! Walk the HIR and stamp [`HirAllocStrategy`] on every allocation
//! site. The decision lives entirely in sema so codegen becomes a
//! transcripteur — for each `HeapAlloc` / `SharedAlloc` /
//! `ArenaAlloc` / `MallocArray` / `ArrayRepeat` site it reads the
//! strategy and dispatches to the matching emission path.
//!
//! Pre-condition : `transforms::uninit_alloc` has already flipped
//! `ArrayRepeat.uninit_ok` where applicable so the classifier sees
//! the final shape.
//!
//! Post-condition : every reachable allocation site has a non-default
//! `strategy` (and, for `MallocArray`, a finalised `runtime_check`).

mod strategy;
#[cfg(test)]
mod tests;

use axle_hir::{
    HirAllocStrategy, HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind,
};

/// Top-level entry point: visit every function body, stamping each
/// allocation site with its finalised strategy.
pub(in crate::hir_builder) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        visit_block(&mut f.body);
    }
}

fn visit_block(block: &mut HirBlock) {
    for stmt in &mut block.stmts {
        visit_stmt(stmt);
    }
    if let Some(tail) = block.result.as_deref_mut() {
        visit_expr(tail);
    }
}

fn visit_stmt(stmt: &mut HirStmt) {
    match &mut stmt.kind {
        HirStmtKind::Expression(e) => visit_expr(e),
        HirStmtKind::VariableDecl(d) => {
            if let Some(init) = d.init.as_mut() {
                visit_expr(init);
            }
        }
        HirStmtKind::Return(opt) => {
            if let Some(e) = opt.as_mut() {
                visit_expr(e);
            }
        }
        HirStmtKind::If(s) => {
            visit_expr(&mut s.condition);
            visit_block(&mut s.then_block);
            if let Some(else_block) = s.else_block.as_mut() {
                visit_block(else_block);
            }
            if let Some(elif) = s.else_if.as_deref_mut() {
                visit_stmt(elif);
            }
        }
        HirStmtKind::While(s) => {
            visit_expr(&mut s.condition);
            visit_block(&mut s.body);
        }
        HirStmtKind::DoWhile(s) => {
            visit_block(&mut s.body);
            visit_expr(&mut s.condition);
        }
        HirStmtKind::ForOf(s) => {
            visit_expr(&mut s.iterable);
            visit_block(&mut s.body);
        }
        HirStmtKind::ForIn(s) => {
            visit_expr(&mut s.iterable);
            visit_block(&mut s.body);
        }
        HirStmtKind::ForLoop(s) => {
            if let Some(init) = s.init.as_deref_mut() {
                visit_stmt(init);
            }
            if let Some(cond) = s.condition.as_mut() {
                visit_expr(cond);
            }
            if let Some(step) = s.update.as_mut() {
                visit_expr(step);
            }
            visit_block(&mut s.body);
        }
        HirStmtKind::Switch(s) => {
            visit_expr(&mut s.value);
            for case in s.cases.iter_mut() {
                visit_block(&mut case.body);
            }
            if let Some(default) = s.default.as_mut() {
                visit_block(default);
            }
        }
        HirStmtKind::Block(b) => visit_block(b),
        HirStmtKind::TryCatch(s) => {
            visit_block(&mut s.try_block);
            for c in s.catches.iter_mut() {
                visit_block(&mut c.body);
            }
        }
        HirStmtKind::Synchronized(s) => {
            if let Some(lock) = s.lock.as_mut() {
                visit_expr(lock);
            }
            visit_block(&mut s.body);
        }
        HirStmtKind::Defer(inner) => visit_stmt(inner),
        HirStmtKind::Throw(t) => visit_expr(&mut t.value),
        HirStmtKind::Free(e) | HirStmtKind::StringFree(e) | HirStmtKind::MutexDestroy(e) => {
            visit_expr(e)
        }
        HirStmtKind::FreeArray { ptr, .. } => visit_expr(ptr),
        HirStmtKind::StackDtor { ptr, .. } => visit_expr(ptr),
        HirStmtKind::SuperCall(sc) => {
            for a in sc.args.iter_mut() {
                visit_expr(a);
            }
        }
        // Statement variants without nested HirExpr/HirBlock.
        HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Error => {}
    }
}

fn visit_expr(expr: &mut HirExpr) {
    // Stamp at this node (no child borrow yet), then recurse.
    match &mut expr.kind {
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => {
            // Stdlib FFI-handle classes are handled by codegen
            // before any malloc/calloc path — leave the default
            // here, codegen short-circuits. A follow-up sprint can
            // promote that dispatch decision too.
            a.strategy = HirAllocStrategy::LibcMalloc;
        }
        HirExprKind::SharedAlloc(a) => {
            a.strategy = HirAllocStrategy::SharedAlloc;
        }
        HirExprKind::ArenaAlloc(a) => {
            a.strategy = HirAllocStrategy::ArenaBump;
        }
        HirExprKind::MallocArray(m) => {
            let (strat, check) = strategy::decide_malloc_array(m);
            m.strategy = strat;
            m.runtime_check = check;
        }
        HirExprKind::ArrayRepeat {
            value,
            count,
            uninit_ok,
            strategy: strat,
        } => {
            *strat = strategy::decide_array_repeat(value, count, *uninit_ok);
        }
        _ => {}
    }

    // Recurse into children.
    match &mut expr.kind {
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in a.args.iter_mut() {
                visit_expr(arg);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in a.args.iter_mut() {
                visit_expr(arg);
            }
        }
        HirExprKind::MallocArray(m) => visit_expr(&mut m.count),
        HirExprKind::ArrayRepeat {
            value,
            count,
            uninit_ok: _,
            strategy: _,
        } => {
            visit_expr(value);
            visit_expr(count);
        }
        HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
            for e in elems.iter_mut() {
                visit_expr(e);
            }
        }
        HirExprKind::StructInit(s) => {
            for f in s.fields.iter_mut() {
                visit_expr(&mut f.value);
            }
        }
        HirExprKind::TupleAccess { base, index: _ } => visit_expr(base),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => visit_expr(&mut f.receiver),
        HirExprKind::Index(i) => {
            visit_expr(&mut i.receiver);
            visit_expr(&mut i.idx);
        }
        HirExprKind::ArithBinary(b) => {
            visit_expr(&mut b.lhs);
            visit_expr(&mut b.rhs);
        }
        HirExprKind::CmpBinary(b) => {
            visit_expr(&mut b.lhs);
            visit_expr(&mut b.rhs);
        }
        HirExprKind::LogicBinary(b) => {
            visit_expr(&mut b.lhs);
            visit_expr(&mut b.rhs);
        }
        HirExprKind::BitBinary(b) => {
            visit_expr(&mut b.lhs);
            visit_expr(&mut b.rhs);
        }
        HirExprKind::RangeBinary(r) => {
            visit_expr(&mut r.lo);
            visit_expr(&mut r.hi);
        }
        HirExprKind::Unary(u) => visit_expr(&mut u.operand),
        HirExprKind::Cast(c) => visit_expr(&mut c.expr),
        HirExprKind::TypeCheck(t) => visit_expr(&mut t.expr),
        HirExprKind::Call(c) => {
            for a in c.args.iter_mut() {
                visit_expr(a);
            }
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts.iter_mut() {
                visit_expr(p);
            }
        }
        HirExprKind::Assign(a) => visit_expr(&mut a.value),
        HirExprKind::Compound(c) => visit_expr(&mut c.value),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::ShareOwned(inner)
        | HirExprKind::TryUnwrapShared(inner)
        | HirExprKind::Spawn(inner) => visit_expr(inner),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            visit_expr(inner)
        }
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => visit_block(b),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            visit_expr(&mut c.cond);
            visit_expr(&mut c.then_expr);
            visit_expr(&mut c.else_expr);
        }
        HirExprKind::Match(m) => {
            visit_expr(&mut m.scrutinee);
            for arm in m.arms.iter_mut() {
                if let Some(g) = arm.guard.as_mut() {
                    visit_expr(g);
                }
                visit_expr(&mut arm.body);
            }
        }
        HirExprKind::NullCoalesce(nc) => {
            visit_expr(&mut nc.lhs);
            visit_expr(&mut nc.rhs);
        }
        HirExprKind::Await(a) => {
            visit_expr(&mut a.future);
            if let Some(t) = a.timeout.as_mut() {
                visit_expr(t);
            }
        }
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

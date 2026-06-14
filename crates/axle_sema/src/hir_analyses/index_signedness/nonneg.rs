//! Pass 1 — collect every local id provably ≥ 0 for the per-fn
//! `index_signedness` analysis.

use super::literal_nonneg;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirForPattern, HirStmt, HirStmtKind, LocalId};
use std::collections::HashSet;

/// Collect every local id that is provably ≥ 0 in `body`.
pub(super) fn compute_nonneg_locals(body: &HirBlock) -> HashSet<LocalId> {
    let mut collector = NonNegCollector {
        nonneg: HashSet::new(),
        written: HashSet::new(),
    };
    collector.collect_block(body);
    // Demote any nonneg-seeded local that got written later. The
    // conservative model: any write through `Assign`/`Compound`/
    // `IncDec` poisons the proof — we don't track value flow.
    collector
        .nonneg
        .retain(|id| !collector.written.contains(id));
    collector.nonneg
}

struct NonNegCollector {
    nonneg: HashSet<LocalId>,
    written: HashSet<LocalId>,
}

impl NonNegCollector {
    fn collect_block(&mut self, block: &HirBlock) {
        for stmt in &block.stmts {
            self.collect_stmt(stmt);
        }
        if let Some(tail) = &block.result {
            self.collect_expr(tail);
        }
    }

    fn collect_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = &d.init {
                    if literal_nonneg(init) {
                        self.nonneg.insert(d.local);
                    }
                    self.collect_expr(init);
                }
            }
            HirStmtKind::ForOf(s) => {
                if let HirForPattern::Identifier(id) = &s.pattern {
                    if let HirExprKind::RangeBinary(r) = &s.iterable.kind {
                        if literal_nonneg(&r.lo) {
                            self.nonneg.insert(*id);
                        }
                    }
                }
                self.collect_expr(&s.iterable);
                self.collect_block(&s.body);
            }
            HirStmtKind::ForLoop(fl) => {
                if let Some(init) = fl.init.as_deref() {
                    self.collect_stmt(init);
                }
                if let Some(c) = fl.condition.as_ref() {
                    self.collect_expr(c);
                }
                if let Some(u) = fl.update.as_ref() {
                    self.collect_expr(u);
                }
                self.collect_block(&fl.body);
            }
            HirStmtKind::While(w) => {
                self.collect_expr(&w.condition);
                self.collect_block(&w.body);
            }
            HirStmtKind::DoWhile(d) => {
                self.collect_block(&d.body);
                self.collect_expr(&d.condition);
            }
            HirStmtKind::If(i) => {
                self.collect_expr(&i.condition);
                self.collect_block(&i.then_block);
                if let Some(b) = &i.else_block {
                    self.collect_block(b);
                }
                if let Some(elif) = &i.else_if {
                    self.collect_stmt(elif);
                }
            }
            HirStmtKind::Block(b) => self.collect_block(b),
            HirStmtKind::TryCatch(tc) => {
                self.collect_block(&tc.try_block);
                for c in &tc.catches {
                    self.collect_block(&c.body);
                }
                if let Some(fb) = &tc.finally_block {
                    self.collect_block(fb);
                }
            }
            HirStmtKind::Synchronized(s) => self.collect_block(&s.body),
            HirStmtKind::Defer(inner) => self.collect_stmt(inner),
            HirStmtKind::Expression(e) | HirStmtKind::Return(Some(e)) => {
                self.collect_expr(e);
            }
            HirStmtKind::Throw(t) => self.collect_expr(&t.value),
            HirStmtKind::Free(e) | HirStmtKind::StringFree(e) | HirStmtKind::MutexDestroy(e) => {
                self.collect_expr(e);
            }
            HirStmtKind::FreeArray { ptr, .. } => self.collect_expr(ptr),
            HirStmtKind::StackDtor { ptr, .. } => self.collect_expr(ptr),
            HirStmtKind::DropOwnedObject { ptr, .. } => self.collect_expr(ptr),
            HirStmtKind::DropEnumPayload { .. } => {}
            HirStmtKind::DropArray { ptr, .. } => self.collect_expr(ptr),
            HirStmtKind::SuperCall(sc) => {
                for a in &sc.args {
                    self.collect_expr(a);
                }
            }
            HirStmtKind::Return(None)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Error => {}
        }
    }

    fn collect_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => {
                if let Some(id) = a.target.as_local() {
                    self.written.insert(id);
                }
                self.collect_expr(&a.value);
            }
            HirExprKind::Compound(c) => {
                if let Some(id) = c.target.as_local() {
                    self.written.insert(id);
                }
                self.collect_expr(&c.value);
            }
            HirExprKind::IncDec(d) => {
                if let Some(id) = d.target.as_local() {
                    self.written.insert(id);
                }
            }
            HirExprKind::AddrOf(inner) => {
                // `&local` escapes; conservatively assume the
                // address-taker writes through it. Demote.
                if let HirExprKind::Local(id) = &inner.kind {
                    self.written.insert(*id);
                }
                self.collect_expr(inner);
            }
            HirExprKind::ArithBinary(b) => {
                self.collect_expr(&b.lhs);
                self.collect_expr(&b.rhs);
            }
            HirExprKind::CmpBinary(b) => {
                self.collect_expr(&b.lhs);
                self.collect_expr(&b.rhs);
            }
            HirExprKind::LogicBinary(b) => {
                self.collect_expr(&b.lhs);
                self.collect_expr(&b.rhs);
            }
            HirExprKind::BitBinary(b) => {
                self.collect_expr(&b.lhs);
                self.collect_expr(&b.rhs);
            }
            HirExprKind::RangeBinary(r) => {
                self.collect_expr(&r.lo);
                self.collect_expr(&r.hi);
            }
            HirExprKind::Unary(u) => self.collect_expr(&u.operand),
            HirExprKind::Cast(c) => self.collect_expr(&c.expr),
            HirExprKind::TypeCheck(t) => self.collect_expr(&t.expr),
            HirExprKind::Call(c) => {
                for a in &c.args {
                    self.collect_expr(a);
                }
            }
            HirExprKind::StringConcat { parts } => {
                for p in parts {
                    self.collect_expr(p);
                }
            }
            HirExprKind::NullCoalesce(n) => {
                self.collect_expr(&n.lhs);
                self.collect_expr(&n.rhs);
            }
            HirExprKind::If(c) | HirExprKind::Ternary(c) => {
                self.collect_expr(&c.cond);
                self.collect_expr(&c.then_expr);
                self.collect_expr(&c.else_expr);
            }
            HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
                for x in elems {
                    self.collect_expr(x);
                }
            }
            HirExprKind::ArrayRepeat { value, count, .. } => {
                self.collect_expr(value);
                self.collect_expr(count);
            }
            HirExprKind::StructInit(s) => {
                for fi in &s.fields {
                    self.collect_expr(&fi.value);
                }
            }
            HirExprKind::Index(i) => {
                self.collect_expr(&i.receiver);
                self.collect_expr(&i.idx);
            }
            HirExprKind::Field(fd) | HirExprKind::SafeField(fd) => {
                self.collect_expr(&fd.receiver);
            }
            HirExprKind::TupleAccess { base, .. } => self.collect_expr(base),
            HirExprKind::Deref(inner) | HirExprKind::Spawn(inner) => self.collect_expr(inner),
            HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
                self.collect_expr(inner)
            }
            HirExprKind::ShareOwned(inner)
            | HirExprKind::TryUnwrapShared(inner)
            | HirExprKind::Downgrade(inner)
            | HirExprKind::UpgradeWeak(inner)
            | HirExprKind::WeakDec(inner) => self.collect_expr(inner),
            HirExprKind::Await(a) => self.collect_expr(&a.future),
            HirExprKind::TaskIsAlive(task) => self.collect_expr(task),
            HirExprKind::FutureIsDone(fut) => self.collect_expr(fut),
            HirExprKind::AwaitTimeout(at) => {
                self.collect_expr(&at.future);
                self.collect_expr(&at.millis);
            }
            HirExprKind::CoroCreate(cc) => {
                for a in &cc.args {
                    self.collect_expr(a);
                }
            }
            HirExprKind::EnumCtor { payload, .. } => {
                for a in payload {
                    self.collect_expr(a);
                }
            }
            HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => self.collect_block(b),
            HirExprKind::Match(m) => {
                self.collect_expr(&m.scrutinee);
                for arm in &m.arms {
                    if let Some(g) = &arm.guard {
                        self.collect_expr(g);
                    }
                    self.collect_expr(&arm.body);
                }
            }
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                for arg in &a.args {
                    self.collect_expr(arg);
                }
            }
            HirExprKind::ArenaAlloc(a) => {
                for arg in &a.args {
                    self.collect_expr(arg);
                }
            }
            HirExprKind::MallocArray(m) => self.collect_expr(&m.count),
            HirExprKind::IntLiteral(_)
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
}

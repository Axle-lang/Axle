//! Pass 1 — collect every local id provably ≥ 0 for the per-fn
//! `index_signedness` analysis.

use super::literal_nonneg;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirForPattern, HirLValue, HirStmt, HirStmtKind, LocalId,
};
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
                if let Some(b) = i.else_block() {
                    self.collect_block(b);
                }
                if let Some(elif) = i.else_if() {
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
            HirStmtKind::ReclaimSlot { place, .. } => self.collect_expr(place),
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

    /// Descend into the sub-expressions a write *target* carries
    /// (`arr[i = -1] = …`, `arr[i++] = …`, `*(p[j--]) = …`). The
    /// bare-local case is already recorded as `written` by the caller;
    /// here we only mirror the canonical lvalue descent so an `Assign`
    /// / `Compound` / `IncDec` nested inside the target poisons the
    /// `nonneg` proof of the locals it writes. Without this, a hidden
    /// write to an index local stays invisible and codegen could `zext`
    /// a genuinely negative index into an out-of-bounds GEP.
    fn collect_lvalue(&mut self, lv: &HirLValue) {
        match lv {
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
            HirLValue::Field { receiver, .. } => self.collect_expr(receiver),
            HirLValue::Index { receiver, idx, .. } => {
                self.collect_expr(receiver);
                self.collect_expr(idx);
            }
            HirLValue::Deref(inner) => self.collect_expr(inner),
        }
    }

    fn collect_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => {
                if let Some(id) = a.target.as_local() {
                    self.written.insert(id);
                }
                self.collect_lvalue(&a.target);
                self.collect_expr(&a.value);
            }
            HirExprKind::Compound(c) => {
                if let Some(id) = c.target.as_local() {
                    self.written.insert(id);
                }
                self.collect_lvalue(&c.target);
                self.collect_expr(&c.value);
            }
            HirExprKind::IncDec(d) => {
                if let Some(id) = d.target.as_local() {
                    self.written.insert(id);
                }
                self.collect_lvalue(&d.target);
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
            HirExprKind::Ternary(c) => {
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
            HirExprKind::MatchType(m) => {
                for arm in &m.arms {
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        BoundsCheckPolicy, HirAssignExpr, HirIncDecExpr, HirNodeId, HirType, HirVariableDecl,
        IncDecOp, IndexSignedness,
    };

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn int_lit(n: i64) -> HirExpr {
        expr(HirExprKind::IntLiteral(n))
    }

    fn local_read(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn decl(local: u32, init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: format!("v{local}"),
                ty: HirType::I64,
                init,
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn index_lvalue(receiver: HirExpr, idx: HirExpr) -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::Signed,
            check: BoundsCheckPolicy::Checked,
        }
    }

    #[test]
    fn test_compute_nonneg_literal_init_seeds_local() {
        // `let i = 0;` with no later write → i is provably nonneg.
        let body = block(vec![decl(0, Some(int_lit(0)))]);
        let set = compute_nonneg_locals(&body);
        assert!(set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_negative_init_does_not_seed_local() {
        // `let i = -1;` → i is not nonneg.
        let body = block(vec![decl(0, Some(int_lit(-1)))]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_later_assign_demotes_local() {
        // `let i = 0; i = -1;` → any write demotes, even to a literal.
        let assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(int_lit(-1)),
        }));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(assign)]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_addrof_demotes_local() {
        // `let i = 0; &i;` → address taken → conservatively demoted.
        let addr = expr(HirExprKind::AddrOf(Box::new(local_read(0))));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(addr)]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_forof_literal_lo_seeds_induction() {
        // `for i of 0..n { }` → induction seeded nonneg from `lo = 0`.
        use axle_hir::{HirForOfStmt, HirForPattern, HirRangeBinary, RangeSignedness};
        let range = expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(int_lit(0)),
            hi: Box::new(local_read(9)),
            signedness: RangeSignedness::MixedSigned,
        }));
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: range,
                body: block(vec![]),
                vectorize_hint: None,
                has_outer_continue: false,
                arena_per_iteration: false,
                unroll_directive: Default::default(),
            }),
            Span::dummy(),
        );
        let set = compute_nonneg_locals(&block(vec![for_of]));
        assert!(set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_assign_in_lvalue_index_demotes() {
        // `let i = 0; arr[i = -1] = 5;` — the write to `i` is nested in
        // the target lvalue's index, not the bare-local target. Without
        // descending into the target it would stay nonneg → codegen
        // would `zext` a negative index. Locks the lvalue-descent fix.
        let nested_assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(int_lit(-1)),
        }));
        let outer = expr(HirExprKind::Assign(HirAssignExpr {
            target: index_lvalue(local_read(1), nested_assign),
            value: Box::new(int_lit(5)),
        }));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(outer)]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_incdec_in_lvalue_index_demotes() {
        // `let i = 0; arr[i++] = 5;` — inc-dec nested in the target.
        let bump = expr(HirExprKind::IncDec(HirIncDecExpr {
            target: HirLValue::Local(LocalId::new(0)),
            op: IncDecOp::PostInc,
        }));
        let outer = expr(HirExprKind::Assign(HirAssignExpr {
            target: index_lvalue(local_read(1), bump),
            value: Box::new(int_lit(5)),
        }));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(outer)]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }
}

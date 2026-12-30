//! Random-access detector.
//!
//! Identifies loops whose body holds an indexed read whose index is
//! **scattered** with respect to the for-of induction variable — it moves, but
//! not in step with the loop. Such a read sits at the end of a serial chain —
//! compute the index, then load, then store it back — and bumping the unroll
//! factor puts several of those chains in flight at once.
//!
//! What counts as scattered is the answer of [`LoopInductions::class_of`].
//! Asking it of the whole index expression is what lets the detector see a
//! *composed* index. `count1[seq[idx]]` scatters exactly as `count2[k]` does
//! after `let k = seq[idx] * 4 + seq[idx + 1]`; only the second names its index.
//! Reading the index's shape instead — a bare non-induction `Local` — answers
//! for the spelling and misses the first.
//!
//! A counter the body steps by a literal once per turn (`source = source + 3`)
//! moves in step with the loop, so it walks the table in order like the
//! induction variable does
//! ([`axle_sema_facts::place::induction::LoopInductions`]). Taking it for a
//! scatter would boost a loop the back end already vectorises, and the copies
//! multiply the vector width.
//!
//! **The win is the chain, not the cache miss**, and the difference decides
//! whether the table's size belongs in the condition. It does not: the factor
//! pays most where the table fits L1 and least where it misses to DRAM, so a
//! floor on the table's byte size — which a miss-latency reading calls for —
//! removes the boost exactly where it is worth the most. Doing it is a net loss
//! on `tests/bench/algorithms/nucleotides`, built from the small histograms such
//! a floor drops. The sweep behind that is on
//! [`axle_common::limits::RANDOM_ACCESS_UNROLL_FACTOR`]; what belongs here is
//! that this detector reports a read on its **shape** alone, and deliberately
//! asks nothing about how large the table is.
//!
//! A read-modify-write target (`arr[v] += 1`, `arr[v]++`) counts as such a
//! read: the slot is loaded before it is stored. A plain store target
//! (`arr[v] = x`) does not — nothing is loaded through it.
//!
//! The expression walk is **deliberately conservative**: it descends
//! the common arithmetic / call / collection shapes but treats every
//! other `HirExprKind` as carrying no indexed read of interest
//! (the empty arm of [`walk_expr_children`]). An `arr[v]` buried inside, say,
//! a `StructInit` field or an alloc-count sub-expression is therefore
//! *under-detected* (missed boost), never *over-detected* (false
//! boost). Since the directive is a perf hint with no correctness
//! bearing, missing one is benign — the trade-off is intentional, not
//! an oversight.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_facts::place::index::IndexClass;
use axle_sema_facts::place::induction::LoopInductions;

/// `true` when `body` contains an indexed read whose index is scattered with
/// respect to the for-of `induction` local and the counters `body` steps in
/// lockstep with it.
pub(super) fn has_non_affine_indexed_read(body: &HirBlock, induction: LocalId) -> bool {
    let mut scan = Scan {
        inductions: LoopInductions::of_loop(induction, body),
        found: false,
    };
    scan.block(body);
    scan.found
}

/// The walk's state: the locals every index is classified against, and whether
/// one has already answered [`IndexClass::Scattered`] — the walk stops
/// descending once it has, since one such read decides the loop.
struct Scan {
    inductions: LoopInductions,
    found: bool,
}

impl Scan {
    /// Record `idx`, used as the index of a read, when it scatters.
    fn index(&mut self, idx: &HirExpr) {
        if self.inductions.class_of(idx) == IndexClass::Scattered {
            self.found = true;
        }
    }
}

impl Scan {
    fn block(&mut self, b: &HirBlock) {
        for s in &b.stmts {
            self.stmt(s);
        }

        if let Some(tail) = &b.result {
            self.expr(tail);
        }
    }

    fn stmt(&mut self, s: &HirStmt) {
        match &s.kind {
            HirStmtKind::Expression(e) => {
                if let HirExprKind::Assign(a) = &e.kind {
                    self.lvalue_write(&a.target);
                    self.expr(&a.value);
                    return;
                }

                if let HirExprKind::Compound(c) = &e.kind {
                    self.lvalue_rmw(&c.target);
                    self.expr(&c.value);
                    return;
                }

                if let HirExprKind::IncDec(d) = &e.kind {
                    self.lvalue_rmw(&d.target);
                    return;
                }
                self.expr(e);
            }
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = &d.init {
                    self.expr(init);
                }
            }
            HirStmtKind::If(s) => {
                self.expr(&s.condition);
                self.block(&s.then_block);

                if let Some(eb) = s.else_block() {
                    self.block(eb);
                }

                if let Some(elif) = s.else_if() {
                    self.stmt(elif);
                }
            }
            HirStmtKind::While(w) => {
                self.expr(&w.condition);
                self.block(&w.body);
            }
            HirStmtKind::DoWhile(d) => {
                self.block(&d.body);
                self.expr(&d.condition);
            }
            HirStmtKind::ForOf(f) => self.block(&f.body),
            HirStmtKind::ForLoop(f) => self.block(&f.body),
            HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => self.block(b),
            HirStmtKind::Return(Some(e)) => self.expr(e),
            HirStmtKind::Throw(t) => self.expr(&t.value),
            HirStmtKind::Free(e) => self.expr(e),
            // No indexed read this detector tracks, or a sub-tree it does
            // not descend into. Enumerated explicitly (no wildcard) so a
            // new `HirStmtKind` forces a decision here.
            HirStmtKind::Return(None)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
    }

    /// The target of a plain store (`a[v] = x`). The slot is written, never
    /// read, so the target's own index contributes no load; only an indexed
    /// read *buried inside* the receiver / index (`a[helper[j]] = x`) does.
    fn lvalue_write(&mut self, lv: &HirLValue) {
        match lv {
            HirLValue::Index { receiver, idx, .. } => {
                self.expr(receiver);
                self.expr(idx);
            }
            HirLValue::Field { receiver, .. } => self.expr(receiver),
            HirLValue::Deref(e) => self.expr(e),
            // A bare `Local` / `Param` write target carries no indexed read.
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        }
    }

    /// The target of a read-modify-write (`a[v] += x`, `a[v]++`, and the
    /// `a[v] = a[v] OP x` long-hand sema rebuilds into the same node). Unlike a
    /// plain store the slot is *loaded* before it is written, so an indexed
    /// target is exactly the scattered load this detector exists to find — its
    /// index is classified just as [`Self::expr`]'s own `Index` arm classifies a
    /// stand-alone read's.
    fn lvalue_rmw(&mut self, lv: &HirLValue) {
        if let HirLValue::Index { idx, .. } = lv {
            self.index(idx);
        }
        self.lvalue_write(lv);
    }

    fn expr(&mut self, e: &HirExpr) {
        use axle_hir::expr::HirIndexExpr;
        match &e.kind {
            HirExprKind::Index(HirIndexExpr { receiver, idx, .. }) => {
                self.index(idx);
                self.expr(receiver);
                self.expr(idx);
            }
            HirExprKind::Assign(a) => {
                self.lvalue_write(&a.target);
                self.expr(&a.value);
            }
            HirExprKind::Compound(c) => {
                self.lvalue_rmw(&c.target);
                self.expr(&c.value);
            }
            HirExprKind::IncDec(d) => self.lvalue_rmw(&d.target),
            // Every other shape descends through `walk_expr_children`, whose
            // empty arm bounds the conservative under-detection documented on
            // this module.
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => walk_expr_children(e, &mut |sub| self.expr(sub)),
        }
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
        HirExprKind::Ternary(c) => {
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
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => f(inner),
        HirExprKind::Spawn(spawn) => f(&spawn.call),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => f(inner),
        HirExprKind::Await(a) => f(&a.future),
        HirExprKind::HandleIsDone(wait) => {
            f(&wait.handle);
            wait.deadline.iter().for_each(|deadline| f(deadline));
        }
        HirExprKind::HandleIsAlive(t) => f(t),
        HirExprKind::AwaitTimeout(at) => {
            f(&at.future);
            f(&at.deadline);
        }
        HirExprKind::CoroCreate(cc) => {
            for a in &cc.args {
                f(a);
            }
        }
        HirExprKind::JoinCreate(jc) => f(&jc.futures),
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                f(p);
            }
        }
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => {}
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::HirIndexExpr;
    use axle_hir::stmt::HirStmt;

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn index_read(receiver: u32, idx: HirExpr) -> HirExpr {
        expr(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local(receiver)),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::Signed,
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }))
    }

    fn body_of(e: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(e), Span::dummy())],
            Span::dummy(),
        )
    }

    #[test]
    fn test_has_non_affine_indexed_read_non_induction_idx_is_true() {
        // `arr[v]` where `v` (local#1) is not the induction (local#0).
        let body = body_of(index_read(2, local(1)));
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    #[test]
    fn test_has_non_affine_indexed_read_induction_idx_is_false() {
        // `arr[i]` where `i` is the induction local — affine, no boost.
        let body = body_of(index_read(2, local(0)));
        assert!(!has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    #[test]
    fn test_has_non_affine_indexed_read_literal_idx_is_false() {
        // `arr[3]` — constant index, not a local read.
        let body = body_of(index_read(2, expr(HirExprKind::IntLiteral(3))));
        assert!(!has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    fn bool_lit() -> HirExpr {
        expr(HirExprKind::BoolLiteral(true))
    }

    /// A non-affine indexed read buried inside an `if`'s `then` block is
    /// still detected — the detector must descend into nested control
    /// flow, not just the loop's top-level statement list.
    #[test]
    fn test_has_non_affine_indexed_read_descends_into_if_then_block() {
        use axle_hir::stmt::{HirBlock as Block, HirIfStmt};
        let then_stmt = HirStmt::new(
            HirStmtKind::Expression(index_read(2, local(1))),
            Span::dummy(),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: Block::new(vec![then_stmt], Span::dummy()),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let body = Block::new(vec![if_stmt], Span::dummy());
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// A non-affine indexed read inside a nested `while` body is detected
    /// — `collect_stmt`'s `While` arm must recurse into its own body.
    #[test]
    fn test_has_non_affine_indexed_read_descends_into_nested_while() {
        let inner = HirStmt::new(
            HirStmtKind::Expression(index_read(2, local(1))),
            Span::dummy(),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
                condition: bool_lit(),
                body: HirBlock::new(vec![inner], Span::dummy()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![while_stmt], Span::dummy());
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// `arr[v] + 1` — the indexed read is an operand of an arithmetic
    /// binary, reached only through `walk_expr_children`'s `ArithBinary`
    /// arm, not a top-level expression.
    #[test]
    fn test_has_non_affine_indexed_read_inside_arith_binary_operand() {
        let plus_one = expr(HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(index_read(2, local(1))),
            rhs: Box::new(expr(HirExprKind::IntLiteral(1))),
            unified_ty: HirType::I64,
            exactness: Default::default(),
        }));
        let body = body_of(plus_one);
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// `arr2[v] = 5;` — a non-affine index used only as the **write
    /// target** of an assignment is NOT detected. `collect_lvalue_write`'s
    /// `Index` arm recurses into `receiver` / `idx` looking for a nested
    /// indexed *read* buried in either (e.g. `arr[helper[j]] = 5`); it
    /// does not itself stamp `idx`'s bare local into the indexed set the
    /// way `collect_expr`'s own `Index` arm does for a read. This matches
    /// the module doc's stated scope ("holds an indexed READ arr[v]") —
    /// the detector is a read-side prefetch heuristic, not a general
    /// random-access-pattern detector — so this locks the boundary
    /// rather than silently widening it.
    #[test]
    fn test_has_non_affine_indexed_read_write_target_alone_is_undetected() {
        let assign = expr(HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Index {
                receiver: Box::new(local(2)),
                idx: Box::new(local(1)),
                idx_signedness: IndexSignedness::Signed,
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            },
            value: Box::new(expr(HirExprKind::IntLiteral(5))),
        }));
        let body = body_of(assign);
        assert!(
            !has_non_affine_indexed_read(&body, LocalId::new(0)),
            "a bare indexed write target is out of this read-side detector's scope"
        );
    }

    /// `let y = arr[v];` — a non-affine indexed read inside a
    /// `VariableDecl` initialiser is detected.
    #[test]
    fn test_has_non_affine_indexed_read_in_variable_decl_init() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: LocalId::new(5),
                name: "y".into(),
                ty: HirType::I64,
                init: Some(index_read(2, local(1))),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![decl], Span::dummy());
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// `return arr[v];` — a non-affine indexed read inside a `return`
    /// value is detected.
    #[test]
    fn test_has_non_affine_indexed_read_in_return_value() {
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(index_read(2, local(1)))),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![ret], Span::dummy());
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// Documented conservative gap: an indexed read buried inside a
    /// `StructInit` field is NOT descended into (`walk_expr_children`'s
    /// `_ => {}` catch-all). This locks the intentional
    /// under-detection — a future accidental widening of the walk would
    /// flip this test, which is the point.
    #[test]
    fn test_has_non_affine_indexed_read_struct_init_field_is_undetected() {
        let struct_init = expr(HirExprKind::StructInit(axle_hir::expr::HirStructInit {
            ty: TypeId::new(0),
            fields: vec![axle_hir::expr::HirFieldInit {
                index: FieldIndex::new(0),
                value: index_read(2, local(1)),
                span: Span::dummy(),
            }],
            name_span: Span::dummy(),
        }));
        let body = body_of(struct_init);
        assert!(
            !has_non_affine_indexed_read(&body, LocalId::new(0)),
            "a StructInit field is an intentionally undetected shape"
        );
    }

    /// A non-affine indexed read inside a nested `do-while` body is
    /// detected — `collect_stmt`'s `DoWhile` arm must recurse into its
    /// own body, symmetric with the `While` case.
    #[test]
    fn test_has_non_affine_indexed_read_descends_into_nested_do_while() {
        let inner = HirStmt::new(
            HirStmtKind::Expression(index_read(2, local(1))),
            Span::dummy(),
        );
        let do_while = HirStmt::new(
            HirStmtKind::DoWhile(axle_hir::stmt::HirDoWhileStmt {
                body: HirBlock::new(vec![inner], Span::dummy()),
                condition: bool_lit(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![do_while], Span::dummy());
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// A non-affine indexed read inside a nested C-style `for` body is
    /// detected — `collect_stmt`'s `ForLoop` arm.
    #[test]
    fn test_has_non_affine_indexed_read_descends_into_nested_for_loop() {
        let inner = HirStmt::new(
            HirStmtKind::Expression(index_read(2, local(1))),
            Span::dummy(),
        );
        let for_loop = HirStmt::new(
            HirStmtKind::ForLoop(axle_hir::stmt::HirForLoopStmt {
                init: None,
                condition: None,
                update: None,
                body: HirBlock::new(vec![inner], Span::dummy()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![for_loop], Span::dummy());
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// A non-affine indexed read inside a nested `Block` statement (a
    /// bare `{ … }`) is detected — `collect_stmt`'s `Block` arm.
    #[test]
    fn test_has_non_affine_indexed_read_descends_into_nested_block() {
        let inner = HirStmt::new(
            HirStmtKind::Expression(index_read(2, local(1))),
            Span::dummy(),
        );
        let block_stmt = HirStmt::new(
            HirStmtKind::Block(HirBlock::new(vec![inner], Span::dummy())),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![block_stmt], Span::dummy());
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// `throw arr[v];` — a non-affine indexed read inside a `throw`'s
    /// value is detected — `collect_stmt`'s `Throw` arm.
    #[test]
    fn test_has_non_affine_indexed_read_in_throw_value() {
        let throw = HirStmt::new(
            HirStmtKind::Throw(axle_hir::stmt::HirThrowStmt {
                value: index_read(2, local(1)),
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![throw], Span::dummy());
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// `arr[v] += 1;` — a compound assignment loads the slot before it
    /// stores it, so an indexed RMW *target* is a read the detector must
    /// see, even though the same shape as a plain store target is not
    /// (see [`test_has_non_affine_indexed_read_write_target_alone_is_undetected`]).
    /// This is the shape sema rebuilds `arr[v] = arr[v] + 1` into, so
    /// without it the long-hand spelling silently loses its unroll boost.
    #[test]
    fn test_has_non_affine_indexed_read_compound_target_is_detected() {
        let compound = expr(HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
            exactness: Default::default(),
            op: CompoundOp::Arith(ArithOp::Add),
            target: HirLValue::Index {
                receiver: Box::new(local(2)),
                idx: Box::new(local(1)),
                idx_signedness: IndexSignedness::Signed,
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            },
            value: Box::new(expr(HirExprKind::IntLiteral(1))),
        }));
        let body = body_of(compound);
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// `arr[i]++` on the induction local is affine — the RMW target is a
    /// read, but a *sequential* one, so it earns no boost.
    #[test]
    fn test_has_non_affine_indexed_read_incdec_target_on_induction_is_false() {
        let inc = expr(HirExprKind::IncDec(axle_hir::expr::HirIncDecExpr {
            exactness: Default::default(),
            target: HirLValue::Index {
                receiver: Box::new(local(2)),
                idx: Box::new(local(0)),
                idx_signedness: IndexSignedness::Signed,
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            },
            op: IncDecOp::PostInc,
        }));
        let body = body_of(inc);
        assert!(!has_non_affine_indexed_read(&body, LocalId::new(0)));
    }

    /// `arr2[v] += arr[w];` — the *value* side of a compound assignment
    /// is a read position and IS detected (unlike the write-target side,
    /// see [`test_has_non_affine_indexed_read_write_target_alone_is_undetected`]).
    #[test]
    fn test_has_non_affine_indexed_read_in_compound_value() {
        let compound = expr(HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
            exactness: Default::default(),
            op: CompoundOp::Arith(ArithOp::Add),
            target: HirLValue::Local(LocalId::new(3)),
            value: Box::new(index_read(2, local(1))),
        }));
        let body = body_of(compound);
        assert!(has_non_affine_indexed_read(&body, LocalId::new(0)));
    }
}

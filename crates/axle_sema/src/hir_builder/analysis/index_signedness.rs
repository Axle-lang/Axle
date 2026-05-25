//! Stamp `idx_signedness` on every `HirIndexExpr`, `signedness` on
//! every `HirRangeBinary`, and `known_nonneg` on every `HirLocal`
//! provably ≥ 0.
//!
//! The decision was historically open-coded in codegen
//! (`mem::index::idx_is_nonneg`, `loops::range::literal_nonneg` +
//! the `BindingState::nonneg_locals` set repopulated by every
//! for-of). Moving it to sema removes the mutable ephemeral state
//! from codegen and lets codegen read the variants exhaustively
//! ("codegen reads, sema decides").
//!
//! # Propagation rule
//!
//! A local is `known_nonneg` when ALL its initialisers + assigns
//! produce a non-negative value. The current pass approximates
//! conservatively :
//!   - the for-of induction over a `lo..hi` whose `lo` is a literal
//!     ≥ 0 (matches the historic codegen path),
//!   - locals declared with an `IntLiteral(n)` init where `n >= 0`
//!     and no later `Assign` / `Compound` / `IncDec` writes
//!     (single-pass approximation: any write demotes the local).
//!
//! Anything else stays `false`. Future widening (positive arithmetic
//! ops, monotonic loop induction) belongs in a follow-up.

use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirForPattern, HirLValue, HirProgram, HirStmt, HirStmtKind,
    IndexSignedness, LocalId, RangeSignedness,
};
use std::collections::HashSet;

/// Entry point — run the per-function fixpoint.
pub(in crate::hir_builder) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        let nonneg = compute_nonneg_locals(&f.body);
        for local in f.locals.iter_mut() {
            local.known_nonneg = nonneg.contains(&local.id);
        }
        stamp_block(&mut f.body, &nonneg);
    }
}

/// First pass — collect every local id that is provably ≥ 0.
fn compute_nonneg_locals(body: &HirBlock) -> HashSet<LocalId> {
    let mut collector = NonNegCollector {
        nonneg: HashSet::new(),
        written: HashSet::new(),
    };
    collector.collect_block(body);
    // Demote any nonneg-seeded local that got written later. The
    // conservative model: any write through `Assign`/`Compound`/
    // `IncDec` poisons the proof — we don't track value flow.
    collector.nonneg.retain(|id| !collector.written.contains(id));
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
                    if expr_is_nonneg_constant(init) {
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
            HirStmtKind::ForIn(s) => {
                if let HirForPattern::Identifier(id) = &s.pattern {
                    // for-in always iterates 0..len → induction is
                    // non-negative.
                    self.nonneg.insert(*id);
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
            HirStmtKind::Switch(s) => {
                self.collect_expr(&s.value);
                for case in &s.cases {
                    self.collect_block(&case.body);
                }
                if let Some(d) = &s.default {
                    self.collect_block(d);
                }
            }
            HirStmtKind::Block(b) => self.collect_block(b),
            HirStmtKind::TryCatch(tc) => {
                self.collect_block(&tc.try_block);
                for c in &tc.catches {
                    self.collect_block(&c.body);
                }
            }
            HirStmtKind::Synchronized(s) => self.collect_block(&s.body),
            HirStmtKind::Defer(inner) => self.collect_stmt(inner),
            HirStmtKind::Expression(e) | HirStmtKind::Throw(e) | HirStmtKind::Return(Some(e)) => {
                self.collect_expr(e);
            }
            HirStmtKind::Free(e) | HirStmtKind::StringFree(e) | HirStmtKind::MutexDestroy(e) => {
                self.collect_expr(e);
            }
            HirStmtKind::FreeArray { ptr, .. } => self.collect_expr(ptr),
            HirStmtKind::StackDtor { ptr, .. } => self.collect_expr(ptr),
            HirStmtKind::SuperCall(sc) => {
                for a in &sc.args {
                    self.collect_expr(a);
                }
            }
            HirStmtKind::Return(None)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Unset(_)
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
                if let HirLValue::Local(id) = a.target {
                    self.written.insert(id);
                }
                self.collect_expr(&a.value);
            }
            HirExprKind::Compound(c) => {
                if let HirLValue::Local(id) = c.target {
                    self.written.insert(id);
                }
                self.collect_expr(&c.value);
            }
            HirExprKind::IncDec(d) => {
                if let HirLValue::Local(id) = d.target {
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
            // Recurse into every other shape via the same dispatch
            // table the stamp pass uses, just on the immutable side.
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
            HirExprKind::ShareOwned(inner) | HirExprKind::TryUnwrapShared(inner) => {
                self.collect_expr(inner)
            }
            HirExprKind::Await(a) => {
                self.collect_expr(&a.future);
                if let Some(t) = &a.timeout {
                    self.collect_expr(t);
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

/// Stamp pass — second walk that fills the HIR variants based on
/// the precomputed `nonneg` set.
fn stamp_block(block: &mut HirBlock, nonneg: &HashSet<LocalId>) {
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
        HirStmtKind::Expression(e) | HirStmtKind::Throw(e) => stamp_expr(e, nonneg),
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
        _ => {}
    }
}

fn stamp_expr(expr: &mut HirExpr, nonneg: &HashSet<LocalId>) {
    // Stamp at this node.
    match &mut expr.kind {
        HirExprKind::Index(i) => {
            i.idx_signedness = classify_idx(&i.idx, nonneg);
        }
        HirExprKind::RangeBinary(r) => {
            r.signedness = if literal_nonneg(&r.lo) && literal_nonneg(&r.hi) {
                RangeSignedness::BothNonNeg
            } else {
                RangeSignedness::MixedSigned
            };
        }
        HirExprKind::Assign(a) => stamp_lvalue(&mut a.target, nonneg),
        HirExprKind::Compound(c) => stamp_lvalue(&mut c.target, nonneg),
        HirExprKind::IncDec(d) => stamp_lvalue(&mut d.target, nonneg),
        // Handle block/match/alloc here so we can pass `nonneg`
        // through; walk_children_mut handles the rest.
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
    // Recurse into children.
    walk_children_mut(expr, &mut |sub| stamp_expr(sub, nonneg));
}

fn stamp_lvalue(lv: &mut axle_hir::HirLValue, nonneg: &HashSet<LocalId>) {
    if let axle_hir::HirLValue::Index {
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

/// `true` when `expr` is a literal integer ≥ 0.
fn literal_nonneg(expr: &HirExpr) -> bool {
    matches!(&expr.kind, HirExprKind::IntLiteral(n) if *n >= 0)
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

/// `true` when `expr` is a literal non-negative initialiser shape.
/// Used at variable-decl time to seed `known_nonneg`.
fn expr_is_nonneg_constant(expr: &HirExpr) -> bool {
    literal_nonneg(expr)
}

#[allow(dead_code)]
fn walk_children_dispatch<'a>(e: &'a HirExpr, f: &mut dyn FnMut(&'a HirExpr)) {
    match &e.kind {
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
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                f(p);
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
        HirExprKind::StructInit(s) => {
            for fi in &s.fields {
                f(&fi.value);
            }
        }
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) | HirExprKind::Spawn(inner) => {
            f(inner)
        }
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            f(inner)
        }
        HirExprKind::ShareOwned(inner) | HirExprKind::TryUnwrapShared(inner) => f(inner),
        HirExprKind::Await(a) => {
            f(&a.future);
            if let Some(t) = &a.timeout {
                f(t);
            }
        }
        HirExprKind::Compound(c) => f(&c.value),
        HirExprKind::Assign(a) => f(&a.value),
        HirExprKind::IncDec(_)
        | HirExprKind::Index(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Match(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::MallocArray(_) => {
            // Recursed into above or contain expressions that don't
            // contribute to the nonneg analysis (alloc args run
            // through ctor; index/field handled in walk_children).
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
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::This
        | HirExprKind::Lambda(_)
        | HirExprKind::Error => {}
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
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            f(inner)
        }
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
        HirExprKind::Block(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Match(_) => {
            // Handled inline in `stamp_expr` so the `nonneg` set
            // threads through. Block/Match contain Stmt nodes that
            // `f` (an HirExpr → ()) can't traverse on its own.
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

//! Escape checker for the per-loop arena scope analysis — walks a loop
//! body and decides whether any arena value escapes the iteration. Entry
//! point is [`super::body_qualifies`], which seeds a [`Checker`] and reads
//! back `has_arena_alloc` / `escapes` after the walk. Sets no HIR field
//! itself: it only computes the escape verdict the caller stamps.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId};

use super::{block_has_arena_alloc, expr_is_arena};

pub(super) struct Checker<'a> {
    pub(super) outer_locals: &'a HashSet<LocalId>,
    pub(super) body_locals: HashSet<LocalId>,
    /// Origin-based arena set (see [`super::collect_arena_origin_locals`]).
    /// The escape gates key on this, not on the `ArenaRef` type, so an
    /// auto-promoted value (typed `HeapOwned<T>`) is still caught.
    pub(super) arena_locals: &'a HashSet<LocalId>,
    pub(super) has_arena_alloc: bool,
    pub(super) escapes: bool,
}

impl<'a> Checker<'a> {
    fn is_arena_value(&self, expr: &HirExpr) -> bool {
        expr_is_arena(expr, self.arena_locals)
    }
}

impl<'a> HirVisit for Checker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.escapes {
            return;
        }
        match &stmt.kind {
            HirStmtKind::Return(_) | HirStmtKind::Throw(_) => {
                self.escapes = true;
                return;
            }
            // A nested loop with its own arena allocations is opaque
            // for the outer's qualification : if the nested loop
            // ends up `meta.arena_per_iteration = true` (independently
            // qualified), it will reset its allocations at each
            // inner iteration. Any outer-body local that stored an
            // inner-arena ref would dangle within the outer
            // iteration. We can't tell from the outer's vantage
            // point whether the inner will qualify, so conservatively
            // reject the outer whenever a nested loop body carries
            // arena allocations.
            HirStmtKind::While(w) if block_has_arena_alloc(&w.body) => {
                self.escapes = true;
                return;
            }
            HirStmtKind::DoWhile(dw) if block_has_arena_alloc(&dw.body) => {
                self.escapes = true;
                return;
            }
            HirStmtKind::ForLoop(fl) if block_has_arena_alloc(&fl.body) => {
                self.escapes = true;
                return;
            }
            HirStmtKind::ForOf(fo) if block_has_arena_alloc(&fo.body) => {
                self.escapes = true;
                return;
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.escapes {
            return;
        }
        if matches!(expr.kind, HirExprKind::ArenaAlloc(_)) {
            self.has_arena_alloc = true;
        }
        match &expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Call(call) => {
                for arg in &call.args {
                    if self.is_arena_value(arg) {
                        self.escapes = true;
                        return;
                    }
                }
            }
            HirExprKind::Assign(a) if self.is_arena_value(&a.value) => {
                // Writing an arena ref through an lvalue. Safe iff
                // the lvalue resolves to a body-local. Any other
                // shape (field / index / deref / param / outer
                // local) might smuggle the ref past the reset, so
                // conservatively reject.
                let safe_target = match &a.target {
                    HirLValue::Local(id) => {
                        self.body_locals.contains(id) && !self.outer_locals.contains(id)
                    }
                    _ => false,
                };
                if !safe_target {
                    self.escapes = true;
                    return;
                }
            }
            // An arena ref embedded in an aggregate (`{ f: ref }`,
            // `[ref]`, `(ref, …)`, `Variant(ref)`, `[ref; n]`), behind
            // `&ref`, or laundered through a `Cast` can be smuggled past
            // the per-iteration reset: the *containing* value's type is
            // the struct / array / tuple / enum / pointer / cast target,
            // not `ArenaRef`, so the `Assign`-value gate above never
            // sees it. The aggregate may then be returned, stored in
            // an outer-scope binding, or handed to a callee, leaving
            // a dangling pointer into the reset region. Conservatively
            // reject the loop whenever an arena-typed child appears
            // in one of these container positions.
            HirExprKind::StructInit(s)
                if s.fields.iter().any(|fi| self.is_arena_value(&fi.value)) =>
            {
                self.escapes = true;
                return;
            }
            HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems)
                if elems.iter().any(|e| self.is_arena_value(e)) =>
            {
                self.escapes = true;
                return;
            }
            HirExprKind::HeapArrayInit { elements, .. }
                if elements.iter().any(|e| self.is_arena_value(e)) =>
            {
                self.escapes = true;
                return;
            }
            // A spread/concat copies each segment's value into a heap buffer
            // that outlives the arena scope — an arena-typed segment escapes,
            // exactly as a `HeapArrayInit` element does.
            HirExprKind::ArrayConcat { segments, .. }
                if segments.iter().any(|seg| match seg {
                    axle_hir::HirArraySegment::One(e) | axle_hir::HirArraySegment::Spread(e) => {
                        self.is_arena_value(e)
                    }
                }) =>
            {
                self.escapes = true;
                return;
            }
            HirExprKind::EnumCtor { payload, .. }
                if payload.iter().any(|e| self.is_arena_value(e)) =>
            {
                self.escapes = true;
                return;
            }
            HirExprKind::ArrayRepeat { value, .. } if self.is_arena_value(value) => {
                self.escapes = true;
                return;
            }
            HirExprKind::AddrOf(inner) if self.is_arena_value(inner) => {
                self.escapes = true;
                return;
            }
            HirExprKind::Cast(c) if self.is_arena_value(&c.expr) => {
                self.escapes = true;
                return;
            }
            // No arena-ref smuggling at this node. Leaves/reads/operators
            // carry no arena ref out; the guarded container/escape arms above
            // fall through here when their child is NOT arena-typed. The
            // opaque-capture kinds (`Spawn`/`AsyncBlock`/`Lambda`/`CoroCreate`)
            // need no dedicated gate: a lambda is `E0700`-unimplemented, a
            // spawn/async-block capturing an arena ref needs closure capture
            // (also unimplemented), and a spawn/async *call* is a nested
            // `Call` reached by `walk_hir_expr` below — so its arena-typed
            // args hit the `Call` arm. Independently, the upstream
            // arena-promotion pass frame-escapes every spawn/async operand, so
            // an escaping alloc never becomes an `ArenaAlloc` this pass could
            // reset. Enumerated (not `_`) so a NEW `HirExprKind` that can carry
            // an arena ref into an escaping position breaks this match — the
            // compile-time guard against the arena-promotion UAF class (an
            // arena ref smuggled through `EnumCtor` / `ArrayRepeat` / `Cast`).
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
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

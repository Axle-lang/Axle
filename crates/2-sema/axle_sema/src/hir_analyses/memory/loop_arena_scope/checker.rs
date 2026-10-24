//! Escape checker for the per-loop arena scope analysis — walks a loop
//! body and decides whether any arena value escapes the iteration. Entry
//! point is [`super::body_qualifies`], which seeds a [`Checker`] and reads
//! back `has_arena_alloc` / `escapes` after the walk. Sets no HIR field
//! itself: it only computes the escape verdict the caller stamps.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirArraySegment, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId};

use super::origin::{block_has_arena_alloc, expr_is_arena};

pub(super) struct Checker<'a> {
    pub(super) outer_locals: &'a HashSet<LocalId>,
    pub(super) body_locals: HashSet<LocalId>,
    /// Origin-based arena set (see [`super::origin::collect_arena_origin_locals`]).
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
            // A nested loop with its own arena allocations is opaque: whether
            // it qualifies (and resets per iteration) is unknowable from the
            // outer's vantage, and an outer local storing an inner-arena ref
            // would dangle. Conservatively reject the outer.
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
                // Writing an arena ref through an lvalue. Safe iff the lvalue
                // resolves to a body-local; any other shape (field / index / deref /
                // param / outer local) might smuggle the ref past the reset — reject.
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
            // An arena ref embedded in an aggregate (or behind `&` / a `Cast`) escapes
            // the `Assign`-value gate above, since the containing value's type is not
            // `ArenaRef`. It could be stored or returned and dangle past the reset.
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
                    HirArraySegment::One(e) | HirArraySegment::Spread(e) => self.is_arena_value(e),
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
            // No arena-ref smuggling here: leaves and reads carry none, and the
            // guarded arms fall through only when their child is not arena-typed.
            // A new variant breaks this match rather than passing unreviewed.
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
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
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

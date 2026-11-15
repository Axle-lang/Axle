//! Escape checker for one loop body — walks it and decides whether any arena
//! value escapes the iteration. Entry point is [`super::IterationArena::of`],
//! which seeds a [`Checker`] and reads back `has_arena_alloc` / `escapes` after
//! the walk. Sets no HIR field itself: it only computes the verdict the callers
//! act on.
//!
//! A nested loop is walked like any other statement: its body runs inside
//! one iteration of this loop, so every arena value it bumps is reclaimed by
//! this loop's rewind at the latest, and the same gates decide whether one
//! reaches a place that outlives this iteration.
//!
//! Every gate is monotone in the arena origins: a reading that counts more
//! allocations as arena storage ([`super::ArenaStorage::Placeable`]) refuses
//! every body the stamped reading refuses, and more.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirArraySegment, HirCallExpr, HirExpr, HirExprKind, HirLValue, HirSpawn, HirStmt, HirStmtKind,
    HirType, LocalId,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::origin::ArenaOrigins;

pub(super) struct Checker<'a> {
    pub(super) outer_locals: &'a HashSet<LocalId>,
    pub(super) body_locals: HashSet<LocalId>,
    /// Origin-based arena set (see [`ArenaOrigins`]). The escape gates key on
    /// this, not on the `ArenaRef` type, so an auto-promoted value (typed
    /// `HeapOwned<T>`) is still caught.
    pub(super) origins: &'a ArenaOrigins,
    /// What each callee does with its arguments — the one definition the
    /// frame-escape walk reads too, so a callee the arena pass trusts with a
    /// value is trusted here on the same terms.
    pub(super) facts: &'a OwnershipFacts,
    pub(super) has_arena_alloc: bool,
    pub(super) escapes: bool,
}

impl<'a> Checker<'a> {
    fn is_arena_value(&self, expr: &HirExpr) -> bool {
        self.origins.names_arena_storage(expr)
    }

    /// Whether the call keeps an arena argument past the iteration.
    ///
    /// A position only lends its argument when the callee keeps nothing of it
    /// and the call's value (`result`) is a number, a `bool`, a `char` or
    /// `void`, which cannot name it ([`OwnershipFacts::lends_arg`]). An
    /// unresolved callee, a trait slot one implementer of which keeps the
    /// value, an `own` or parked parameter, an `async` callee and a move into a
    /// container all keep it.
    fn call_keeps_an_arena_arg(&self, call: &HirCallExpr, result: &HirType) -> bool {
        call.args.iter().enumerate().any(|(i, arg)| {
            self.is_arena_value(arg) && !self.facts.lends_arg(&call.target, i, result)
        })
    }

    /// Whether a launch hands an arena value to a task: the task runs past the
    /// launching statement on a stack of its own, so whatever the callee does
    /// with it, the iteration's rewind would recycle it under the task.
    fn launch_takes_an_arena_value(&self, spawn: &HirSpawn) -> bool {
        let operands = spawn.launch_args();
        self.is_arena_value(&spawn.call) || operands.iter().any(|a| self.is_arena_value(a))
    }

    /// The value a statement carries out of the function, if any.
    fn exit_value(stmt: &HirStmt) -> Option<&HirExpr> {
        match &stmt.kind {
            HirStmtKind::Return(value) => value.as_ref(),
            HirStmtKind::Throw(throw) => Some(&throw.value),
            // Leaves no frame: a nested loop and every other statement is
            // walked, and its expressions are gated where they appear.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Free(_)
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
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Error => None,
        }
    }
}

impl<'a> HirVisit for Checker<'a> {
    /// A `return` or a `throw` leaves through the function's exit chain, whose
    /// rewind goes back to the mark the frame inherited — below this loop's
    /// mark — after running every finalizer registered since. So the exit
    /// reclaims the iteration's storage whether or not the loop rewinds, and
    /// only the value carried out matters: one that names an arena value of
    /// the body dangles in the caller or the handler.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.escapes {
            return;
        }
        if Self::exit_value(stmt).is_some_and(|value| self.is_arena_value(value)) {
            self.escapes = true;
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.escapes {
            return;
        }
        if self.origins.storage().holds(expr) {
            self.has_arena_alloc = true;
        }
        match &expr.kind {
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Call(call) if self.call_keeps_an_arena_arg(call, &expr.ty) => {
                self.escapes = true;
                return;
            }
            HirExprKind::Spawn(spawn) if self.launch_takes_an_arena_value(spawn) => {
                self.escapes = true;
                return;
            }
            // The arguments move into a coroutine frame the `Future` owns,
            // which outlives the iteration.
            HirExprKind::CoroCreate(create)
                if create.args.iter().any(|a| self.is_arena_value(a)) =>
            {
                self.escapes = true;
                return;
            }
            // Its body runs on a coroutine frame after the iteration may have
            // rewound, and what it reads is no argument this walk can see.
            HirExprKind::AsyncBlock(_) if !self.origins.is_empty() => {
                self.escapes = true;
                return;
            }
            HirExprKind::Assign(a) if self.is_arena_value(&a.value) => {
                // Writing an arena ref through an lvalue. Safe iff the lvalue
                // resolves to a body-local; any other shape (field / index / deref /
                // param / outer local) might smuggle the ref past the reset — reject.
                let safe_target = match &a.target {
                    HirLValue::Local(id) => {
                        self.body_locals.contains(id) && !self.outer_locals.contains(id)
                    }
                    HirLValue::Param(_)
                    | HirLValue::Field { .. }
                    | HirLValue::Index { .. }
                    | HirLValue::Deref(_)
                    | HirLValue::Error => false,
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
            | HirExprKind::Call(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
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

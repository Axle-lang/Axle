//! Escape checker for one loop body — walks it and decides whether any arena
//! value escapes the iteration. Entry point is [`super::IterationArena::read`],
//! which seeds a [`Checker`] and reads back the first arena allocation and the
//! first escape after the walk. Sets no HIR field itself: it only computes the
//! verdict the callers act on.
//!
//! A nested loop is walked like any other statement: its body runs inside
//! one iteration of this loop, so every arena value it bumps is reclaimed by
//! this loop's rewind at the latest, and the same gates decide whether one
//! reaches a place that outlives this iteration.
//!
//! Every gate is monotone in the arena origins: a reading that counts more
//! allocations as arena storage ([`super::ArenaStorage::Placeable`]) refuses
//! every body the stamped reading refuses, and more.
//!
//! The first escape the walk meets is the one kept, with the route it took and
//! the expression it was met at: the walk stops at it, so there is never a second.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirArraySegment, HirCallExpr, HirExpr, HirExprKind, HirLValue, HirSpawn};
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::origin::ArenaOrigins;
use super::route::EscapeRoute;
use super::verdict::IterationEscape;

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
    /// The first expression that bumps arena storage.
    pub(super) first_alloc: Option<HirNodeId>,
    /// The first arena value found reaching a place the iteration does not own.
    pub(super) escape: Option<IterationEscape>,
}

impl Checker<'_> {
    fn is_arena_value(&self, expr: &HirExpr) -> bool {
        self.origins.names_arena_storage(expr)
    }

    fn escaped(&self) -> bool {
        self.escape.is_some()
    }

    fn escapes_through(&mut self, route: EscapeRoute, at: &HirExpr) {
        self.escape = Some(IterationEscape { route, at: at.id });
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
}

impl Checker<'_> {
    /// The route `expr` itself hands an arena value out of the iteration, if it
    /// does.
    ///
    /// One arm per variant with no wildcard: a variant added to the HIR breaks
    /// this match instead of passing unreviewed. Leaves and reads carry no arena
    /// ref, and a guarded arm answers `None` when its child is not an arena value,
    /// so the walk then descends into the children.
    fn escape_route(&self, expr: &HirExpr) -> Option<EscapeRoute> {
        match &expr.kind {
            HirExprKind::Prefetch(_) => None,
            HirExprKind::Call(call) => {
                EscapeRoute::KeptByCall.when(self.call_keeps_an_arena_arg(call, &expr.ty))
            }
            HirExprKind::Spawn(spawn) => {
                EscapeRoute::Launched.when(self.launch_takes_an_arena_value(spawn))
            }
            // The arguments move into a coroutine frame the `Future` owns,
            // which outlives the iteration.
            HirExprKind::CoroCreate(create) => EscapeRoute::CoroutineArgument
                .when(create.args.iter().any(|a| self.is_arena_value(a))),
            // Its body runs on a coroutine frame after the iteration may have
            // rewound, and what it reads is no argument this walk can see.
            HirExprKind::AsyncBlock(_) => {
                EscapeRoute::ReadByAsyncBlock.when(!self.origins.is_empty())
            }
            HirExprKind::Assign(a) => {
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
                EscapeRoute::StoredOutsideIteration
                    .when(self.is_arena_value(&a.value) && !safe_target)
            }
            // An arena ref embedded in an aggregate (or behind `&` / a `Cast`) escapes
            // an `Assign`-value gate, since the containing value's type is not
            // `ArenaRef`. It could be stored or returned and dangle past the reset.
            HirExprKind::StructInit(s) => EscapeRoute::HeldByAggregate
                .when(s.fields.iter().any(|fi| self.is_arena_value(&fi.value))),
            HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
                EscapeRoute::HeldByAggregate.when(elems.iter().any(|e| self.is_arena_value(e)))
            }
            HirExprKind::HeapArrayInit { elements, .. } => {
                EscapeRoute::HeldByAggregate.when(elements.iter().any(|e| self.is_arena_value(e)))
            }
            // A spread/concat copies each segment's value into a heap buffer
            // that outlives the arena scope — an arena-typed segment escapes,
            // exactly as a `HeapArrayInit` element does.
            HirExprKind::ArrayConcat { segments, .. } => {
                EscapeRoute::HeldByAggregate.when(segments.iter().any(|seg| match seg {
                    HirArraySegment::One(e) | HirArraySegment::Spread(e) => self.is_arena_value(e),
                }))
            }
            HirExprKind::EnumCtor { payload, .. } => {
                EscapeRoute::HeldByAggregate.when(payload.iter().any(|e| self.is_arena_value(e)))
            }
            HirExprKind::ArrayRepeat { value, .. } => {
                EscapeRoute::HeldByAggregate.when(self.is_arena_value(value))
            }
            HirExprKind::AddrOf(inner) => {
                EscapeRoute::AddressTaken.when(self.is_arena_value(inner))
            }
            HirExprKind::Cast(c) => EscapeRoute::Cast.when(self.is_arena_value(&c.expr)),
            // Literals and constant leaves name no storage.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::SelfExpr
            | HirExprKind::ScopedPath { .. } => None,
            // Place reads: the value a projection names is walked through its
            // receiver, and gated where it is stored, returned or passed.
            HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_) => None,
            // Operators compute from their operands; an arena operand leaves
            // only through the site that takes the result, whose gate asks
            // `is_arena_value` about the whole expression.
            HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::TypeCheck(_) => None,
            // Allocations produce storage of their own; the bump is recorded as
            // `first_alloc`, and an arena value leaves only through a site
            // that takes it.
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_) => None,
            // Refcount and handle shapes keep the value on the storage it
            // already names.
            HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_) => None,
            // Branching and closure values: each child is walked, and only a
            // value taken out by a site above escapes.
            HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Compound(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_) => None,
            // Await and handle queries read a result; the operand walk reaches
            // any arena value they take.
            HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::JoinCreate(_) => None,
            HirExprKind::Error => None,
        }
    }
}

impl HirVisit for Checker<'_> {
    /// A `return` or a `throw` leaves through the function's exit chain, whose
    /// rewind goes back to the mark the frame inherited — below this loop's
    /// mark — after running every finalizer registered since. So the exit
    /// reclaims the iteration's storage whether or not the loop rewinds, and
    /// only the value carried out matters: one that names an arena value of
    /// the body dangles in the caller or the handler. A nested loop and every
    /// other statement is walked, and its expressions are gated where they
    /// appear.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.escaped() {
            return;
        }
        let carried_arena_value = stmt.exit_value().filter(|value| self.is_arena_value(value));
        if let Some(value) = carried_arena_value {
            self.escapes_through(EscapeRoute::ExitValue, value);
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.escaped() {
            return;
        }
        if self.first_alloc.is_none() && self.origins.storage().holds(expr) {
            self.first_alloc = Some(expr.id);
        }
        if let Some(route) = self.escape_route(expr) {
            self.escapes_through(route, expr);
            return;
        }
        walk_hir_expr(self, expr);
    }
}

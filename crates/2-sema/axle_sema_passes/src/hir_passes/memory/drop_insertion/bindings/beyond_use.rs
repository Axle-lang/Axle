//! Whether a statement may hand a binding on, or only uses it.
//!
//! A statement mentions the binding *beyond a use* unless every appearance is
//! one of: a read of a field or an element whose value names no storage, a
//! store into one of its fields, or an argument the callee only lends
//! ([`OwnershipFacts::lends_arg`]). Anything else is a statement the value may
//! leave through: a field read that yields a pointer (`return t.child` must not
//! release `t` under the child it returns), and any launch, closure or
//! coroutine in the statement, whose body may name the binding after the
//! statement ends — the call inside `spawn f(t)` lends `t` to nobody.
//!
//! `if (c) { return t; }` hands `t` on along the path it ends, and nowhere else:
//! that exit spares the value it returns, and the statements after it still owe
//! the release. `return Pack { node: t };` does the same through a part of the
//! literal, `return E::V(t);` too.
//!
//! A machine call never lends here, and for an object that agrees with the
//! release side's door
//! ([`CallMoves::argument_holders`](super::call_moves::CallMoves::argument_holders)):
//! the door strikes the coroutine frame of an object only when the awaited
//! value may name it, and a value that may name it is not a loan either. Asked
//! of the call's own `Future` type, which names no storage, the door would read
//! a loan where the awaiter holds a view.
//!
//! Entry: one binding and one statement or expression. Exit: the answer, `true`
//! whenever the walk cannot tell.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

/// How `return x;`, or a returned literal holding `x`, counts for `x` itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BareReturn {
    /// The binding leaves the body somewhere: what makes it a candidate.
    Leaves,
    /// The value leaves on that path alone, whose exit already spares it
    /// (`ExitRetention::kept_at_return`): the code after the statement is
    /// reached with the value still here.
    SparedByItsExit,
}

/// Whether one binding appears anywhere but in a use that keeps it here.
pub(super) struct BeyondUse<'a> {
    local: LocalId,
    facts: &'a OwnershipFacts,
    bare_return: BareReturn,
    found: bool,
}

impl<'a> BeyondUse<'a> {
    /// The question, asked of `local`.
    pub(super) fn new(local: LocalId, facts: &'a OwnershipFacts, bare_return: BareReturn) -> Self {
        Self {
            local,
            facts,
            bare_return,
            found: false,
        }
    }

    /// `true` when `stmt` may hand the binding on.
    pub(super) fn in_stmt(mut self, stmt: &HirStmt) -> bool {
        self.visit_stmt(stmt);
        self.found
    }

    /// `true` when `expr` may hand the binding on.
    pub(super) fn in_expr(mut self, expr: &HirExpr) -> bool {
        self.visit_expr(expr);
        self.found
    }

    /// `true` when `expr` is the binding itself, the wrappers that keep its
    /// value peeled.
    fn names_it(&self, expr: &HirExpr) -> bool {
        expr.peel_to_local() == Some(self.local)
    }

    /// Read the value of a `return` whose exit spares what it hands out: the
    /// binding itself, or the binding as a part of the literal returned, is no use
    /// beyond that exit.
    fn visit_spared(&mut self, value: &HirExpr) {
        match value.literal_parts() {
            Some(parts) => {
                for part in parts {
                    self.visit_spared(part);
                }
            }
            None if self.names_it(value) => {}
            None => self.visit_expr(value),
        }
    }
}

impl HirVisit for BeyondUse<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.found {
            return;
        }
        match (&stmt.kind, self.bare_return) {
            (HirStmtKind::Return(Some(value)), BareReturn::SparedByItsExit) => {
                self.visit_spared(value)
            }
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        match &expr.kind {
            HirExprKind::Local(read) if *read == self.local => self.found = true,
            // A launch, a closure or a coroutine may read the binding after the
            // statement ends, or capture it without naming it in its body.
            HirExprKind::Spawn(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Closure(_) => self.found = true,
            HirExprKind::Field(field) | HirExprKind::SafeField(field)
                if self.names_it(&field.receiver) && expr.ty.is_primitive_or_void() => {}
            HirExprKind::Index(index)
                if self.names_it(&index.receiver) && expr.ty.is_primitive_or_void() =>
            {
                self.visit_expr(&index.idx);
            }
            HirExprKind::ArrayLen(len) if self.names_it(&len.receiver) => {}
            HirExprKind::Assign(assign) => match &assign.target {
                HirLValue::Field { receiver, .. } if self.names_it(receiver) => {
                    self.visit_expr(&assign.value);
                }
                HirLValue::Index { receiver, idx, .. } if self.names_it(receiver) => {
                    self.visit_expr(idx);
                    self.visit_expr(&assign.value);
                }
                HirLValue::Local(_)
                | HirLValue::Param(_)
                | HirLValue::Field { .. }
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error => walk_hir_expr(self, expr),
            },
            HirExprKind::Call(call) => {
                if let HirCallTarget::Indirect(callee) = &call.target {
                    self.visit_expr(callee);
                }
                for (i, arg) in call.args.iter().enumerate() {
                    let lent =
                        self.names_it(arg) && self.facts.lends_arg(&call.target, i, &expr.ty);
                    if !lent {
                        self.visit_expr(arg);
                    }
                }
            }
            // Another binding's read, a projection of something else, and every
            // form whose operands run now: what matters is in the operands.
            HirExprKind::Local(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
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
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::NewArray(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ShareOwned(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => walk_hir_expr(self, expr),
        }
    }
}

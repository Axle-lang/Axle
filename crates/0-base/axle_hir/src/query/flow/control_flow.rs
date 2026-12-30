//! Structural control-flow queries over the HIR.
//!
//! Pure, side-effect-free recursion over `HirBlock` / `HirStmt` / `HirExpr` —
//! no types, no naming, no allocation. Shared so the consumers cannot drift:
//!
//! - `axle_sema_passes::hir_checks::flow::reachable_return` (E0009 missing return)
//!   asks [`HirBlock::terminates`] with [`TailExpression::Exits`]: a block's tail
//!   expression is the function's implicit return value, so it counts as
//!   termination.
//! - `axle_sema_passes::hir_passes::drop_insertion` asks [`HirStmt::terminates`] with
//!   [`TailExpression::FallsThrough`]: there a tail expression is a fall-through
//!   *value* the dec-hoist still has to run before, so it is **not** an exit.
//!
//! In both, an expression statement terminates when it diverges
//! ([`HirExpr::diverges`]): a call stamped as never returning, or a
//! statement-position `match` / block whose every arm exits. A tail expression
//! that diverges terminates too, whichever [`TailExpression`] is asked: it yields
//! no value, so there is nothing for the caller to run before it.
//!
//! `break` / `continue` are not termination: they leave the enclosing loop, not
//! the function. A caller that needs "leaves the current block" uses
//! [`HirBlock::leaves_join`], which ORs a terminal-jump check on top
//! (see [`jumps`]).

mod jumps;
#[cfg(test)]
mod tests;

use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirBlock, HirElseRef, HirStmt, HirStmtKind};

/// Whether a block's tail expression (`HirBlock::result`) counts as an exit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TailExpression {
    /// The tail is the function's implicit return value: it exits.
    Exits,
    /// The tail is a fall-through value: control still reaches the scope end.
    FallsThrough,
}

impl HirBlock {
    /// `true` when every path through this block leaves the function via
    /// `return` / `throw`, a call that never returns, or a divergent infinite
    /// loop. With [`TailExpression::Exits`] the block's tail expression
    /// (`self.result`) counts as an implicit return; otherwise it is a
    /// fall-through value (see the module doc), unless it diverges itself.
    pub fn terminates(&self, tail: TailExpression) -> bool {
        if self.stmts.is_empty() {
            return self.tail_exits(tail);
        }
        // Any top-level return / throw / never-returning call guarantees the
        // block exits there. Nested exits (inside `if` arms etc.) are handled
        // recursively via `HirStmt::terminates` on the last statement.
        if self.stmts.iter().any(HirStmt::ends_the_block) {
            return true;
        }
        let last_terminates = self.stmts.last().is_some_and(|s| s.terminates(tail));
        last_terminates || self.tail_exits(tail)
    }

    /// Whether the tail expression (`self.result`) leaves the function: as the
    /// implicit return value when `tail` says so, or because it diverges. A tail
    /// typed `void` (`println("x")` ending an `i32` function) is no return value.
    fn tail_exits(&self, tail: TailExpression) -> bool {
        let Some(result) = self.result.as_deref() else {
            return false;
        };
        let is_implicit_return = tail == TailExpression::Exits && result.ty != HirType::Unit;
        is_implicit_return || result.diverges()
    }
}

impl HirStmt {
    /// `true` when this statement leaves the block by itself: a `return`, a
    /// `throw`, or an expression statement that diverges. A statement that only
    /// *contains* an exit (an `if` arm) is asked through [`Self::terminates`].
    fn ends_the_block(&self) -> bool {
        if let HirStmtKind::Expression(e) = &self.kind {
            return e.diverges();
        }
        matches!(self.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_))
    }

    /// `true` when this statement's every path leaves the function via `return` /
    /// `throw`, a call that never returns, or a divergent infinite loop. `tail` is threaded
    /// into nested blocks (see [`HirBlock::terminates`]).
    pub fn terminates(&self, tail: TailExpression) -> bool {
        match &self.kind {
            HirStmtKind::Return(_) | HirStmtKind::Throw(_) => true,
            HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => b.terminates(tail),
            HirStmtKind::If(i) => {
                let then_ok = i.then_block.terminates(tail);
                let else_ok = match i.else_branch() {
                    Some(HirElseRef::Block(b)) => b.terminates(tail),
                    Some(HirElseRef::ElseIf(ei)) => ei.terminates(tail),
                    None => false,
                };
                then_ok && else_ok
            }
            // `try { … } catch { … } finally { … }` terminates when the
            // try-block AND every catch arm terminate, or when a `finally`
            // that itself terminates runs last on every path.
            HirStmtKind::TryCatch(tc) => {
                tc.finally_block
                    .as_ref()
                    .is_some_and(|b| b.terminates(tail))
                    || (tc.try_block.terminates(tail)
                        && tc.catches.iter().all(|c| c.body.terminates(tail)))
            }
            // Transparent wrappers: terminate iff their body does.
            HirStmtKind::Synchronized(s) => s.body.terminates(tail),
            // `while (true) { … }` / `do { … } while (true)` / C-style
            // `for (init; ; update)` with no break reachable from the body's
            // top level never falls through — divergence, not fall-through.
            HirStmtKind::While(w) => {
                matches!(w.condition.kind, HirExprKind::BoolLiteral(true)) && !w.body.can_break()
            }
            HirStmtKind::DoWhile(dw) => {
                matches!(dw.condition.kind, HirExprKind::BoolLiteral(true)) && !dw.body.can_break()
            }
            HirStmtKind::ForLoop(fl) => fl.condition.is_none() && !fl.body.can_break(),
            // An expression statement leaves only through a call that never
            // returns, or a `match` / block whose every arm does.
            HirStmtKind::Expression(e) => e.diverges(),
            // None of these leave the function: a loop with a normal exit condition
            // falls through, and `Break` / `Continue` leave the loop, not the
            // function. Enumerated (no wildcard) so a new `HirStmtKind` forces a
            // decision here.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Defer(_)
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
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => false,
        }
    }

    /// The value this statement carries out of the function: a `return`'s
    /// operand or a `throw`'s exception. `None` for a bare `return` and for
    /// every statement that leaves no frame — a `return` nested in an `if` arm
    /// is that arm's statement, not this one's.
    pub fn exit_value(&self) -> Option<&HirExpr> {
        match &self.kind {
            HirStmtKind::Return(value) => value.as_ref(),
            HirStmtKind::Throw(throw) => Some(&throw.value),
            // Enumerated, no wildcard, like every classifier here: a new
            // statement that leaves the frame must be classified rather than
            // fall to `None`.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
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
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => None,
        }
    }
}

impl HirExpr {
    /// Whether this function tail has no value to return: it is typed `void` and
    /// every path through it leaves the function, as a `match` whose arms all
    /// `return` does. Such a tail is a statement, so nothing converts or returns it.
    ///
    /// Both halves count. A `void` tail that can fall through is a missing return,
    /// which is a refusal and not a statement to run.
    pub fn is_tail_without_value(&self) -> bool {
        self.ty == HirType::Unit && self.diverges()
    }

    /// `true` when evaluating `expr` never yields control back — every path through
    /// it exits the function.
    ///
    /// The question a **tail expression** raises. A block's trailing statement is
    /// lifted into its `result` slot whatever it is, so a `match` written as the
    /// last thing in a body arrives as the function's tail; when every arm returns,
    /// it produces no value and none is owed. That is not the same as "its type is
    /// `Unit`": a `match` with one diverging arm and one that yields is typed
    /// `Unit` too, and it *does* have a value to hand back on the second arm.
    /// Treating that one as a statement would drop the value silently, where
    /// failing to route it is at least a build that stops.
    ///
    /// A call diverges when sema stamped it as never returning
    /// ([`crate::expr::CallEffect::never_returns`]): the runtime's `exit` and panic entry
    /// points. A user function that merely wraps one is not inferred — its body
    /// is unknown while its callers are lowered.
    ///
    /// Conservative towards `false`: an expression this cannot prove diverging is
    /// reported as yielding, which keeps whatever the caller does for a real value.
    pub fn diverges(&self) -> bool {
        match &self.kind {
            HirExprKind::Call(call) => call.effect.never_returns(),
            HirExprKind::Match(m) => {
                !m.arms.is_empty() && m.arms.iter().all(|arm| arm.body.diverges())
            }
            HirExprKind::Block(b) => b.terminates(TailExpression::FallsThrough),
            // Enumerated, no wildcard, like every classifier here: a new expression
            // kind must be *classified* rather than fall to `false`. The default is
            // safe (an unproven expression reads as yielding), but a new diverging
            // shape left here is a tail trying to return a value it does not have.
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
            | HirExprKind::Index(_)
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
            | HirExprKind::Ternary(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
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
            | HirExprKind::Error => false,
        }
    }
}

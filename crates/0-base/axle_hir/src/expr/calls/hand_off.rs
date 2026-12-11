//! Which expression kinds may let another task run before the enclosing
//! statement completes.
//!
//! Entry: any [`HirExprKind`]. Exit: `true` iff evaluating the node can launch,
//! resume or register a task. The classification is about the node, not its
//! subtree: a caller still descends into subexpressions.

use crate::expr::HirExprKind;

impl HirExprKind {
    /// Whether evaluating `self` may let another task run before the enclosing
    /// statement completes — a task launch (`Spawn`, `AsyncBlock`), a suspension
    /// (`Await`, `AwaitTimeout`), or a registration with the runtime scheduler
    /// (`CoroCreate`, `JoinCreate`).
    ///
    /// The one table of the task-launch and suspension forms that every guard
    /// which must not outlive a hand-off classifies by: the field-barrier scan,
    /// the conditional-fault guard-kill walk and the field-release writer
    /// summary. A form listed here hands off control in all of them, so the list
    /// is written once. A `Call` is not decided here: whether a callee parks or
    /// writes is a fact of the callee, which each guard reads on its own.
    ///
    /// Exhaustive, with no wildcard: a new expression kind is a compile error here
    /// until it is placed. A hand-off left out lets a stale guard through on every
    /// side — a field relation read as still true, an out-of-bounds access, a
    /// buffer released under a view another task still reads.
    pub fn hands_off_to_another_task(&self) -> bool {
        match self {
            HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => true,
            HirExprKind::Call(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::IntLiteral(_)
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
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => false,
        }
    }

    /// `true` when evaluating this kind hands control to code whose stores a
    /// walk of the enclosing body cannot see: another task
    /// ([`Self::hands_off_to_another_task`]), a function value, a closure, or an
    /// address through which anything may be written.
    pub fn runs_code_the_walk_cannot_follow(&self) -> bool {
        self.hands_off_to_another_task()
            || matches!(
                self,
                HirExprKind::AddrOf(_)
                    | HirExprKind::Lambda(_)
                    | HirExprKind::Closure(_)
                    | HirExprKind::FnValue(_)
                    | HirExprKind::EnvCapture(_)
            )
    }
}

//! The function an expression turns into a value.
//!
//! Such a function is called later through a binding, a field or a container element, at
//! a site that does not name it. Whoever lists the callers of a function, chooses its
//! calling convention or drops the bodies nothing reaches asks this first.

use axle_hir_core::ids::FunctionId;

use crate::expr::{HirExpr, HirExprKind};

impl HirExpr {
    /// The function this node takes as a value: one named without being called, or the
    /// body of a closure.
    ///
    /// Not a launch, whose target is called by the code that starts the task, nor the
    /// resume function of a coroutine, which the runtime drives.
    ///
    /// No wildcard: a node that takes a function and is missed here is called with a
    /// convention its body was not compiled for.
    pub fn function_as_value(&self) -> Option<FunctionId> {
        match &self.kind {
            HirExprKind::FnValue(function) => Some(*function),
            HirExprKind::Closure(closure) => Some(closure.fid),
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
            | HirExprKind::SelfExpr
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirCallExpr, HirCallTarget, HirSpawn};

    use super::*;

    const TARGET: FunctionId = FunctionId::new(3);

    fn span() -> Span {
        Span::new(0, 1)
    }

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), span(), HirType::Unit, kind)
    }

    fn call() -> HirExpr {
        node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(TARGET),
            args: Vec::new(),
            callee_span: span(),
            effect: Default::default(),
        }))
    }

    #[test]
    fn test_function_as_value_named_function_is_taken() {
        let named = node(HirExprKind::FnValue(TARGET));
        assert_eq!(named.function_as_value(), Some(TARGET));
    }

    #[test]
    fn test_function_as_value_call_and_launch_take_nothing() {
        assert_eq!(call().function_as_value(), None);
        let launch = node(HirExprKind::Spawn(HirSpawn::task(Box::new(call()))));
        assert_eq!(launch.function_as_value(), None);
    }
}

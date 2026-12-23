//! The call whose result a value is, read through an `await`.
//!
//! Entry: any [`HirExpr`]. Exit: the call that produced the expression's value
//! and the type that value is read at, or `None` when the value is not a call's
//! result.
//!
//! `await spawn f(x)` is `f(x)`'s result read at the awaited type. The `Future`
//! handle's own type names no storage, so a question asked of the handle — which
//! argument may this value name? — answers nothing, and the view the awaiter
//! holds would read as a value of its own.

use axle_hir_core::ty::HirType;

use crate::expr::{HirCallExpr, HirExpr, HirExprKind};

/// A call's result as a value holds it.
#[derive(Debug, Clone, Copy)]
pub struct CallResult<'a> {
    /// The call that produced the value.
    pub call: &'a HirCallExpr,
    /// The type the value is read at: the call's own result type, or the
    /// awaited type for an `await` of the call.
    pub read_at: &'a HirType,
}

impl HirExpr {
    /// The call whose result this expression's value is, seen through the
    /// wrappers that name the same value ([`HirExpr::peel_transparent`]) and
    /// through an `await` of the call, launched there or not.
    ///
    /// A wait bounded by a `.timeout(ms)` answers `None`: once it expires the
    /// call is still running, and may read what it was lent.
    #[allow(clippy::wildcard_enum_match_arm)] // one form resumes with the result
    pub fn produced_by_call(&self) -> Option<CallResult<'_>> {
        let value = self.peel_transparent();
        match &value.kind {
            HirExprKind::Await(wait) => {
                let future = wait.future.peel_transparent();
                future.call_it_runs().map(|call| CallResult {
                    call,
                    read_at: &value.ty,
                })
            }
            _ => value.as_call().map(|call| CallResult {
                call,
                read_at: &self.ty,
            }),
        }
    }

    /// The future this value waits for, with a deadline or without, through the
    /// wrappers that name the value.
    #[allow(clippy::wildcard_enum_match_arm)] // two forms wait, and no other
    pub fn awaited_future(&self) -> Option<&HirExpr> {
        match &self.peel_transparent().kind {
            HirExprKind::Await(wait) => Some(&wait.future),
            HirExprKind::AwaitTimeout(wait) => Some(&wait.future),
            _ => None,
        }
    }

    /// The call that settles this future: the one a `spawn` launches, or the
    /// future's own.
    fn call_it_runs(&self) -> Option<&HirCallExpr> {
        let HirExprKind::Spawn(spawn) = &self.kind else {
            return self.as_call();
        };
        spawn.call.as_call()
    }

    /// This node as a call.
    fn as_call(&self) -> Option<&HirCallExpr> {
        let HirExprKind::Call(call) = &self.kind else {
            return None;
        };
        Some(call)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirAwait, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn call() -> HirExpr {
        node(
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    #[test]
    fn test_produced_by_call_of_a_call_is_read_at_its_own_type() {
        let direct = call();
        let result = direct
            .produced_by_call()
            .expect("a call is its own producer");
        assert_eq!(*result.read_at, HirType::Future(Box::new(HirType::I32)));
    }

    #[test]
    fn test_produced_by_call_of_an_await_is_read_at_the_awaited_type() {
        let awaited = node(
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(call()),
                unwind: Default::default(),
            }),
        );
        let result = awaited
            .produced_by_call()
            .expect("an awaited call is the producer");
        assert_eq!(*result.read_at, HirType::I32);
    }

    #[test]
    fn test_produced_by_call_of_a_literal_is_none() {
        assert!(node(HirType::I32, HirExprKind::IntLiteral(0))
            .produced_by_call()
            .is_none());
    }
}

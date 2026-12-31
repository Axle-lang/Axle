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

use crate::expr::{HirCallExpr, HirExpr, HirExprKind, StorageOrigin};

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
    /// A wait bounded by a `.timeout(ms)` answers like any other: the expression only has
    /// a value when the call ended in time. What the call was lent when it did not is the
    /// question of whoever releases it.
    pub fn produced_by_call(&self) -> Option<CallResult<'_>> {
        let StorageOrigin::Call(call) = self.peel_transparent().storage_origin() else {
            return None;
        };
        Some(CallResult {
            call,
            read_at: &self.ty,
        })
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

    /// This node as a call.
    fn as_call(&self) -> Option<&HirCallExpr> {
        let HirExprKind::Call(call) = &self.kind else {
            return None;
        };
        Some(call)
    }

    /// The call a wait for this future resumes with the value of: the one a `spawn`
    /// launches here, or the future's own. `None` for a handle launched somewhere else, a
    /// join, and a launch that builds an object.
    pub fn call_behind_the_future(&self) -> Option<&HirCallExpr> {
        let future = self.peel_transparent();
        let HirExprKind::Spawn(spawn) = &future.kind else {
            return future.as_call();
        };
        spawn.call.as_call()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::SpawnRuntime;

    use crate::expr::{HirAwait, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use crate::expr::{HirAwaitTimeout, HirSpawn};
    use crate::stmt::HirBlock;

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

    /// The nodes that name the value under them.
    const WRAPPERS: [fn(HirExpr) -> HirExpr; 4] = [
        |value| value,
        |value| node(HirType::I32, HirExprKind::AddrOf(Box::new(value))),
        |value| node(HirType::I32, HirExprKind::Deref(Box::new(value))),
        |value| {
            let mut block = HirBlock::new(Vec::new(), Span::dummy());
            block.result = Some(Box::new(value));
            node(HirType::I32, HirExprKind::Block(Box::new(block)))
        },
    ];

    fn awaited(future: HirExpr) -> HirExpr {
        let wait = HirAwait {
            future: Box::new(future),
            unwind: Default::default(),
        };
        node(HirType::I32, HirExprKind::Await(wait))
    }

    fn awaited_within(future: HirExpr) -> HirExpr {
        let wait = HirAwaitTimeout {
            future: Box::new(future),
            deadline: Box::new(node(HirType::I64, HirExprKind::IntLiteral(1))),
            unwind: Default::default(),
        };
        node(HirType::I32, HirExprKind::AwaitTimeout(wait))
    }

    fn launched(call: HirExpr) -> HirExpr {
        let launch = HirSpawn::launch(Box::new(call), SpawnRuntime::Task);
        node(HirType::I32, HirExprKind::Spawn(launch))
    }

    /// Two wrappers over the value and two over the future: the call is found
    /// under every pile, launched there or not, waited for with a deadline or without.
    #[test]
    fn test_produced_by_call_sees_through_every_pile_of_wrappers() {
        for outer in WRAPPERS {
            for inner in WRAPPERS {
                for over_future in WRAPPERS {
                    let seen = |value| outer(inner(value)).produced_by_call().is_some();
                    assert!(seen(call()));
                    assert!(seen(awaited(over_future(call()))));
                    assert!(seen(awaited(over_future(launched(call())))));
                    assert!(
                        !seen(over_future(launched(call()))),
                        "a handle is no result"
                    );
                    assert!(seen(awaited_within(over_future(call()))));
                    assert!(seen(awaited_within(over_future(launched(call())))));
                    assert!(
                        !seen(awaited(awaited(call()))),
                        "the inner wait answers a handle"
                    );
                }
            }
        }
    }

    /// Both waits name the future they wait for, under the same piles.
    #[test]
    fn test_awaited_future_is_named_by_both_waits_under_every_wrapper() {
        for outer in WRAPPERS {
            for wait in [awaited, awaited_within] {
                assert!(outer(wait(launched(call()))).awaited_future().is_some());
            }
            assert!(outer(launched(call())).awaited_future().is_none());
            assert!(outer(call()).awaited_future().is_none());
        }
    }
}

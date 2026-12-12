//! Where a suspension chain begins: a function whose own frame parks — its
//! body awaits or enters a `synchronized` block, or it is declared
//! `@wait(parks)`, as every waiting native is and as a stdlib function reaching
//! one arrives in a compilation that sees no body.
//!
//! The walk reads [`HirExpr::suspension_point`] and
//! [`HirStmt::suspension_point`] rather than listing the variants. It descends
//! through a `spawn`, whose arguments are evaluated on this frame, and stops at
//! an `async { }` block, a body with a frame of its own.

use axle_hir_core::verdict::{SuspensionKind, Wait};

use axle_hir::program::HirFunction;
use axle_hir::query::Probe;
use axle_hir::stmt::HirBlock;

/// Whether `f`'s own frame parks without calling anything that does: it says
/// so, or its body awaits.
///
/// An `async fn` is filtered out by the caller: its suspension is its
/// caller's `await`. The declaration covers a native, which has no body.
pub(crate) fn frame_parks(f: &HirFunction) -> bool {
    f.wait == Wait::Parks || body_leaves_frame(&f.body)
}

/// Whether `body` leaves its own frame, on its own or in an argument it
/// evaluates.
pub(crate) fn body_leaves_frame(body: &HirBlock) -> bool {
    body.any_node(
        |stmt| match stmt.suspension_point() {
            SuspensionKind::LeavesFrame => Probe::Found,
            // Expression-only verdicts; named so a `_` swallows no new form.
            SuspensionKind::OwnsItsOwnFrame | SuspensionKind::IsAnotherBody => Probe::Skip,
            SuspensionKind::DoesNotSuspend => Probe::Descend,
        },
        |expr| match expr.suspension_point() {
            SuspensionKind::LeavesFrame => Probe::Found,
            // Its `await` suspends its own frame, not this one.
            SuspensionKind::IsAnotherBody => Probe::Skip,
            SuspensionKind::OwnsItsOwnFrame | SuspensionKind::DoesNotSuspend => Probe::Descend,
        },
    )
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{
        HirAwait, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn, UnwindEdge,
    };
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, kind)
    }

    fn await_local() -> HirExpr {
        expr(HirExprKind::Await(HirAwait {
            future: Box::new(expr(HirExprKind::Local(LocalId::new(0)))),
            unwind: UnwindEdge::default(),
        }))
    }

    fn body_of(e: HirExpr) -> HirBlock {
        HirBlock::new(vec![HirStmt::new(HirStmtKind::Expression(e), sp())], sp())
    }

    fn with_wait(wait: Wait, body: HirBlock) -> HirFunction {
        HirFunction {
            name: "f".into(),
            body,
            wait,
            ..Default::default()
        }
    }

    #[test]
    fn test_body_leaves_frame_await_at_the_top_is_true() {
        assert!(body_leaves_frame(&body_of(await_local())));
    }

    #[test]
    fn test_body_leaves_frame_await_inside_an_async_block_is_false() {
        let block = expr(HirExprKind::AsyncBlock(Box::new(body_of(await_local()))));
        assert!(
            !body_leaves_frame(&body_of(block)),
            "the block is another body: its `await` parks its own frame"
        );
    }

    #[test]
    fn test_body_leaves_frame_await_in_a_spawn_argument_is_true() {
        let call = expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![await_local()],
            callee_span: sp(),
            effect: Default::default(),
        }));
        let spawn = HirSpawn::task(Box::new(call));
        assert!(
            body_leaves_frame(&body_of(expr(HirExprKind::Spawn(spawn)))),
            "a spawn's arguments are evaluated on this frame"
        );
    }

    #[test]
    fn test_body_leaves_frame_no_await_is_false() {
        assert!(!body_leaves_frame(&body_of(expr(HirExprKind::IntLiteral(
            1
        )))));
    }

    #[test]
    fn test_frame_parks_declared_parks_with_an_empty_body_is_true() {
        assert!(frame_parks(&with_wait(Wait::Parks, HirBlock::empty(sp()))));
    }

    #[test]
    fn test_frame_parks_declared_returns_with_an_empty_body_is_false() {
        assert!(!frame_parks(&with_wait(
            Wait::Returns,
            HirBlock::empty(sp())
        )));
    }

    #[test]
    fn test_frame_parks_undeclared_body_that_awaits_is_true() {
        assert!(frame_parks(&with_wait(
            Wait::Returns,
            body_of(await_local())
        )));
    }
}

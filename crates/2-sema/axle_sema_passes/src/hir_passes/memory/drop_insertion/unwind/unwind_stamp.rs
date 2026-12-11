//! Copying the unwind-cleanup snapshots the walk collected onto the raising
//! nodes they were keyed by.
//!
//! Entry: the working set, keyed by every raising *site* — a call, a
//! constructor allocation, an `Await` / `AwaitTimeout`, a `spawn` — each of
//! those node shapes carrying the list itself ([`axle_sema_facts::cfg::unwind`]).
//! Exit: every named node carries its snapshot. A node the walk never reaches
//! keeps the unstamped state, which replays nothing: a leak on the throwing
//! path, never a second release of a binding the normal path already dropped.

use std::collections::HashMap;

use axle_hir_core::ids::HirNodeId;

use axle_hir::expr::{HirExpr, HirExprKind, UnwindCleanups};
use axle_hir::program::HirProgram;
use axle_hir::visitor;
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::cfg::unwind;

/// Copy each unwind-cleanup snapshot onto the raising node it was keyed by.
pub(in super::super) fn stamp_node_unwind_cleanups(
    program: &mut HirProgram,
    stamps: &HashMap<HirNodeId, UnwindCleanups>,
) {
    if stamps.is_empty() {
        return;
    }
    let mut w = UnwindStamper { stamps };
    for f in &mut program.functions {
        visitor::walk_hir_block_mut(&mut w, &mut f.body);
    }
}

struct UnwindStamper<'a> {
    stamps: &'a HashMap<HirNodeId, UnwindCleanups>,
}

impl HirVisitMut for UnwindStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let Some(cleanups) = self.stamps.get(&expr.id) {
            unwind::set_node_unwind_cleanups(expr, &cleanups.stmts, cleanups.id);
            if let HirExprKind::Call(call) = &mut expr.kind {
                call.effect.set_unwind_withheld(&cleanups.withheld);
            }
        }
        visitor::walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::FunctionId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, WithheldLevel};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    const CALL_NODE: u32 = 7;

    fn marker() -> HirStmt {
        HirStmt::new(HirStmtKind::Break, Span::dummy())
    }

    /// A program whose only statement is a call to node [`CALL_NODE`].
    fn program_calling() -> HirProgram {
        let call = HirExpr::new(
            HirNodeId::new(CALL_NODE),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(call), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        });
        program
    }

    fn stamped_call(program: &HirProgram) -> &HirCallExpr {
        let Some(HirStmtKind::Expression(expr)) =
            program.functions[0].body.stmts.first().map(|s| &s.kind)
        else {
            panic!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(call) = &expr.kind else {
            panic!("the fixture statement is a call");
        };
        call
    }

    /// A site's snapshot lands on its node with both lists: what the unwind edge
    /// replays at once, and what only a frame-leaving exception owes after the
    /// `finally` bodies. Dropping the second write leaves the exception that
    /// leaves the frame without the release of the locals declared before the
    /// `try`.
    #[test]
    fn test_stamp_node_unwind_cleanups_stamps_live_and_withheld_on_a_call() {
        let mut program = program_calling();
        let stamps = HashMap::from([(
            HirNodeId::new(CALL_NODE),
            UnwindCleanups {
                stmts: vec![marker()],
                withheld: vec![WithheldLevel {
                    stmts: vec![marker(), marker()],
                }],
                ..Default::default()
            },
        )]);
        stamp_node_unwind_cleanups(&mut program, &stamps);
        let replay = stamped_call(&program).effect.unwind_replay();
        assert_eq!(replay.stmts.len(), 1);
        assert_eq!(replay.withheld.len(), 1);
        assert_eq!(replay.withheld[0].stmts.len(), 2);
    }

    /// A node no stamp names keeps the unstamped state, which replays nothing.
    #[test]
    fn test_stamp_node_unwind_cleanups_leaves_an_unnamed_node_unstamped() {
        let mut program = program_calling();
        let stamps = HashMap::from([(
            HirNodeId::new(CALL_NODE + 1),
            UnwindCleanups {
                stmts: vec![marker()],
                ..Default::default()
            },
        )]);
        stamp_node_unwind_cleanups(&mut program, &stamps);
        let replay = stamped_call(&program).effect.unwind_replay();
        assert!(replay.stmts.is_empty() && replay.withheld.is_empty());
    }
}

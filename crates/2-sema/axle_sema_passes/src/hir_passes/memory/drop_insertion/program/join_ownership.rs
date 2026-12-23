//! Whether the values a join collects are its own — `HirJoinCreate::collected`.
//!
//! Asked here, on the natural body, because the proof is about each child's
//! launch: a `spawn` or a call to a machine the join's function wrote, whose
//! target leaves its caller the sole owner of what it returns. Machine lowering
//! later replaces those calls with coroutine creations and erases the proof
//! with the signature it was about, so `join_release`, which writes the
//! release a cancelled join runs, reads this stamp instead of asking again.
//!
//! Entry: the body as lowered, before any cleanup is inserted. Exit: every
//! join in the body carries `Owned` when every child is a proven launch,
//! `Borrowed` otherwise — a leak on cancel, never a release of an alias.

use axle_hir_core::verdict::SlotOwnership;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use crate::hir_analyses::memory::launch_result::AwaitedValues;

/// Stamp every join in `body` with whether it owns what it collects.
pub(in super::super) fn stamp_collected(body: &mut HirBlock, awaited: &AwaitedValues<'_>) {
    JoinStamper { awaited }.visit_block(body);
}

struct JoinStamper<'a, 'p> {
    awaited: &'a AwaitedValues<'p>,
}

impl HirVisitMut for JoinStamper<'_, '_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::JoinCreate(join) = &mut expr.kind {
            let collected = if self.awaited.hands_over(&join.futures) {
                SlotOwnership::Owned
            } else {
                SlotOwnership::Borrowed
            };
            join.set_collected(collected);
        }
        walk_hir_expr_mut(self, expr);
    }
}

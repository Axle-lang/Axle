//! Copying the unwind-cleanup snapshots the walk collected onto the raising
//! nodes they were keyed by.
//!
//! Entry: the working set, keyed by every raising *site* — a call, a
//! constructor allocation, an `Await` / `AwaitTimeout`, a `spawn` — each of
//! those node shapes carrying the list itself ([`axle_hir_facts::cfg::unwind`]).
//! Exit: every named node carries its snapshot. A node the walk never reaches
//! keeps the unstamped state, which replays nothing: a leak on the throwing
//! path, never a second release of a binding the normal path already dropped.

use std::collections::HashMap;

use axle_hir::visitor::{self, HirVisitMut};
use axle_hir::{HirExpr, HirNodeId, HirProgram, UnwindCleanups};
use axle_hir_facts::cfg::unwind;

/// Copy each unwind-cleanup snapshot onto the raising node it was keyed by.
pub(super) fn stamp_node_unwind_cleanups(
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
        }
        visitor::walk_hir_expr_mut(self, expr);
    }
}

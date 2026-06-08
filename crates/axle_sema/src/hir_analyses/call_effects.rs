//! Per-call-site effect stamping.
//!
//! Mirrors the facts codegen reads at a `Call` node onto the node itself
//! (`HirCallExpr.effect`), so codegen reads the field instead of an
//! external `HirNodeId`-keyed program map. Today the only such fact is
//! tail-position: this pass copies `tail_call`'s site set onto each call's
//! `effect.tail_position`. The program map stays the source of truth; this
//! pass is its read-side projection.
//!
//! Entry invariant: `tail_call::compute` has run (`tail_call_sites`
//! populated). Exit invariant: every `Call` whose id is in
//! `tail_call_sites` carries `TailPosition::Tail`; all others stay `No`.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirProgram, TailPosition};

/// Stamp `effect.tail_position` on every call from `tail_call_sites`.
pub(crate) fn run(program: &mut HirProgram) {
    // Detach the set so the visitor can hold it as read-only context while
    // mutating `program.functions` through `&mut self`.
    let sites = std::mem::take(&mut program.tail_call_sites);
    let mut pass = CallEffectPass { tail_sites: &sites };
    for f in program.functions.iter_mut() {
        pass.visit_block(&mut f.body);
    }
    program.tail_call_sites = sites;
}

struct CallEffectPass<'a> {
    tail_sites: &'a HashSet<HirNodeId>,
}

impl HirVisitMut for CallEffectPass<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let id = expr.id;
        if let HirExprKind::Call(call) = &mut expr.kind {
            if self.tail_sites.contains(&id) {
                call.effect.tail_position = TailPosition::Tail;
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

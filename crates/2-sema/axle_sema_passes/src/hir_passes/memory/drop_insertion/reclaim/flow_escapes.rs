//! Which candidate values an expression hands out, for the nodes of the flow
//! reclaim's graph (`reclaim::local_cfg`).
//!
//! Two questions, both asked of one expression subtree: which candidates it
//! aliases out through a nested position ([`EscapeWalk`]), and whether a
//! candidate sits inside intra-expression control flow, where a per-node scan
//! could not be exact ([`candidate_in_complex_expr`]).
//!
//! Entry: an expression or a body, and the dense candidate index. Exit: candidate
//! indices, or a refusal the graph builder turns into a fallback to the floor.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use super::aliasing::aliased_operands;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// Collects candidate locals escaping out of an expression subtree via a
/// nested aliasing position (an lvalue store value, an `own`-arg, an
/// aggregate operand).
pub(super) struct EscapeWalk<'a> {
    /// The dense index of each candidate local.
    pub(super) cand_index: &'a HashMap<LocalId, usize>,
    /// Which call arguments a callee keeps, and which its result may name.
    pub(super) callees: CalleeReturns<'a>,
    /// The candidate indices found escaping.
    pub(super) out: &'a mut Vec<usize>,
    /// Nesting depth inside a `spawn` operand. Every candidate read at
    /// depth `> 0` escapes: the thread holds the pointer for its whole
    /// lifetime whatever convention the callee declares, so the slot is no
    /// longer uniquely owned after the spawn. The flow-insensitive twin
    /// (`reclaim_scan::Scan`) applies the same rule; the two stages of one
    /// mechanism must not disagree.
    pub(super) in_spawn: u32,
}

impl EscapeWalk<'_> {
    /// `expr` gets a second name: every candidate whose release would take its value
    /// with it is no longer uniquely owned. The flow-insensitive twin
    /// (`reclaim_scan::Scan::note_escape`) reads the same list.
    pub(super) fn note(&mut self, expr: &HirExpr) {
        let holders = self.callees.locals_releasing(expr);
        let candidates = holders.iter().filter_map(|id| self.cand_index.get(id));
        self.out.extend(candidates);
    }
}

impl HirVisit for EscapeWalk<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.in_spawn > 0 {
            self.note(expr);
        }
        // A candidate moved into an aliasing position is not uniquely owned
        // after the store.
        for operand in aliased_operands(expr, self.callees.facts) {
            self.note(operand);
        }
        // `spawn f(s)` hands `s` to a thread that outlives the spawning
        // frame's next statement, whatever `f`'s parameter convention says,
        // so the whole operand is walked at spawn depth.
        if matches!(expr.kind, HirExprKind::Spawn(_)) {
            self.in_spawn += 1;
            walk_hir_expr(self, expr);
            self.in_spawn -= 1;
        } else {
            walk_hir_expr(self, expr);
        }
    }
}

/// `true` when a candidate local appears inside intra-expression control
/// flow (a ternary / null-coalesce / value-position block / short-circuit /
/// match operand), where a per-node leaf scan could misjudge whether an
/// escape or definition actually happens. The function then bails to the
/// floor.
pub(super) fn candidate_in_complex_expr(
    body: &HirBlock,
    cand_index: &HashMap<LocalId, usize>,
) -> bool {
    struct Probe<'a> {
        cand_index: &'a HashMap<LocalId, usize>,
        in_complex: u32,
        hit: bool,
    }
    impl Probe<'_> {
        fn note_candidate(&mut self, expr: &HirExpr) {
            if let HirExprKind::Local(id) = expr.kind {
                if self.cand_index.contains_key(&id) {
                    self.hit = true;
                }
            }
        }
    }
    impl HirVisit for Probe<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            let complex = matches!(
                expr.kind,
                HirExprKind::Ternary(_)
                    | HirExprKind::NullCoalesce(_)
                    | HirExprKind::LogicBinary(_)
                    | HirExprKind::Block(_)
                    | HirExprKind::Match(_)
                    | HirExprKind::MatchType(_)
            );
            if self.in_complex > 0 {
                self.note_candidate(expr);
            }
            if complex {
                self.in_complex += 1;
                walk_hir_expr(self, expr);
                self.in_complex -= 1;
            } else {
                walk_hir_expr(self, expr);
            }
        }
    }
    let mut p = Probe {
        cand_index,
        in_complex: 0,
        hit: false,
    };
    walk_hir_block(&mut p, body);
    p.hit
}

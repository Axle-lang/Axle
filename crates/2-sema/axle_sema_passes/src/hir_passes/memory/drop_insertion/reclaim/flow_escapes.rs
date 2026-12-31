//! Which candidate values an expression hands out, for the nodes of the flow
//! reclaim's graph (`reclaim::local_cfg`).
//!
//! Two questions, both asked of one expression subtree: which candidates it
//! aliases out through a nested position ([`EscapeWalk`]), and whether a
//! candidate sits inside intra-expression control flow, where a per-node scan
//! could not be exact ([`CandidateUnderAChoice`]).
//!
//! Entry: an expression or a node, and the dense candidate index. Exit: candidate
//! indices, or a refusal the graph builder turns into a fallback to the floor.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, OperandRun};
use axle_hir::visitor::{walk_hir_expr, walk_hir_pattern, walk_hir_stmt, HirVisit};

use axle_sema_facts::cfg::descent::Part;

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

/// Looks for a candidate local inside the control flow of one node's own expressions: a
/// ternary, a null-coalesce, a value-position block, a short-circuit, a `match` something
/// reads. A leaf scan could misjudge there whether an escape or a definition happens.
pub(super) struct CandidateUnderAChoice<'a> {
    cand_index: &'a HashMap<LocalId, usize>,
    /// How many such expressions enclose the one visited.
    choices: u32,
    found: bool,
}

impl<'a> CandidateUnderAChoice<'a> {
    /// `true` when the node standing for `part` holds one.
    pub(super) fn is_in(part: Part<'_>, cand_index: &'a HashMap<LocalId, usize>) -> bool {
        let mut probe = Self {
            cand_index,
            choices: 0,
            found: false,
        };
        match part {
            // A branch or a loop has nodes of its own, so a statement that stands as one
            // holds nothing but expressions.
            Part::Stmt(stmt) => walk_hir_stmt(&mut probe, stmt),
            Part::Expr(expr) | Part::Tail(expr) => probe.visit_expr(expr),
            Part::Pattern(pattern) => walk_hir_pattern(&mut probe, pattern),
            Part::Synthetic => {}
        }
        probe.found
    }
}

impl HirVisit for CandidateUnderAChoice<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = &expr.kind {
            self.found |= self.choices > 0 && self.cand_index.contains_key(id);
        }
        let chooses = match expr.kind.operand_run() {
            OperandRun::OnSomePaths | OperandRun::InItsBlock => true,
            OperandRun::InPlace | OperandRun::Apart => false,
        };
        self.choices += u32::from(chooses);
        walk_hir_expr(self, expr);
        self.choices -= u32::from(chooses);
    }
}

//! The two pre-reads of a body the flow walk depends on: which bindings a
//! region writes, and which bindings are reachable through an alias.
//!
//! Entry: any block, statement or expression. Exit: a set that over-reports.
//! Missing a write would keep a fact the program no longer holds and elide a
//! guard on a zero divisor; reporting one too many only forgets a fact.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    CaptureSource, ExprWrite, HirBlock, HirExpr, HirExprKind, HirForPattern, HirStmt, HirStmtKind,
};

use super::known::Slot;

/// Every binding stored to, declared or iterated over inside the visited region.
#[derive(Default)]
struct WriteCollector {
    slots: HashSet<Slot>,
}

impl HirVisit for WriteCollector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.slots.insert(Slot::Local(decl.local));
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(ExprWrite::Place(target)) = expr.kind.write() {
            if let Some(slot) = Slot::of_lvalue(target) {
                self.slots.insert(slot);
            }
        }
        walk_hir_expr(self, expr);
    }

    fn visit_for_pattern(&mut self, pattern: &HirForPattern) {
        match pattern {
            HirForPattern::Identifier(id) => {
                self.slots.insert(Slot::Local(*id));
            }
            HirForPattern::Destructure(ids) => {
                self.slots.extend(ids.iter().map(|id| Slot::Local(*id)));
            }
        }
    }
}

/// The bindings written anywhere inside `block`.
pub(super) fn written_in_block(block: &HirBlock) -> HashSet<Slot> {
    let mut collector = WriteCollector::default();
    collector.visit_block(block);
    collector.slots
}

/// The bindings written anywhere inside `expr`.
pub(super) fn written_in_expr(expr: &HirExpr) -> HashSet<Slot> {
    let mut collector = WriteCollector::default();
    collector.visit_expr(expr);
    collector.slots
}

/// The bindings written anywhere inside `stmt`, loop induction bindings included.
pub(super) fn written_in_stmt(stmt: &HirStmt) -> HashSet<Slot> {
    let mut collector = WriteCollector::default();
    collector.visit_stmt(stmt);
    collector.slots
}

/// Bindings whose value can change behind the walk's back: an address handed
/// out (`&x`) opens a store channel no statement shows, and a closure capture
/// reads the binding in a frame this walk does not follow.
#[derive(Default)]
struct AliasCollector {
    slots: HashSet<Slot>,
}

impl HirVisit for AliasCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            if let Some(slot) = Slot::of_expr(inner) {
                self.slots.insert(slot);
            }
        }
        walk_hir_expr(self, expr);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        match source {
            CaptureSource::Local(id) => {
                self.slots.insert(Slot::Local(*id));
            }
            CaptureSource::Param(id) => {
                self.slots.insert(Slot::Param(*id));
            }
            CaptureSource::SelfRecv => {}
        }
    }
}

/// The bindings of `body` that may be written through an alias. They never hold
/// a fact.
pub(super) fn aliased_in(body: &HirBlock) -> HashSet<Slot> {
    let mut collector = AliasCollector::default();
    collector.visit_block(body);
    collector.slots
}

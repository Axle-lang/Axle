//! Cutting a loop: its header is an arm the last arm of a turn goes back to, and
//! what follows it is another.
//!
//! ```text
//! arm k    : …; __state = header;
//! header   : …first part of a turn, up to its first wait…
//! …        : …rest of the turn…; __state = header;
//! after    : …what follows the loop…
//! ```
//!
//! Entry: a `while (true)` that waits (`waiting_loops`). Exit: no `break` or
//! `continue` of that loop is left: each is a state store and a `continue` of the
//! dispatch loop, wherever it sits in the turn.

use axle_diagnostics::Span;

use axle_hir::expr::HirExprKind;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirWhileStmt};
use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};

use super::{Exit, Segmenter};

impl Segmenter<'_> {
    /// Cut `turning` from arm `cur`; answers the arm of what follows it.
    pub(super) fn lower_loop(&mut self, turning: HirWhileStmt, cur: usize) -> usize {
        if !matches!(turning.condition.kind, HirExprKind::BoolLiteral(true)) {
            self.report_drift("a loop that waits kept its test in its header");
            return cur;
        }
        let header = self.new_arm();
        let after = self.new_arm();
        self.go_to(cur, header);
        let mut turn = turning.body.stmts;
        let mut jumps = LoopJumps {
            segmenter: self,
            header,
            after,
        };
        for stmt in &mut turn {
            jumps.visit_stmt(stmt);
        }
        self.lower_stmts(turn, header, Exit::Transition(header));
        after
    }

    /// End arm `from` by moving the machine to arm `to`.
    pub(super) fn go_to(&mut self, from: usize, to: usize) {
        let store = self.state_store_at(to);
        self.arms[from].push(store);
        self.record_edge(from, to);
    }

    fn state_store_at(&mut self, arm: usize) -> HirStmt {
        let span = self.span;
        self.rewriter().state_store(arm as i128, span)
    }
}

/// Turns the `break` and `continue` of one loop into moves of the machine. The
/// jumps of a loop inside it are that loop's own.
struct LoopJumps<'s, 'a> {
    segmenter: &'s mut Segmenter<'a>,
    header: usize,
    after: usize,
}

impl LoopJumps<'_, '_> {
    /// `{ __state = arm; continue; }`: the dispatch loop picks the arm up.
    fn jump_to(&mut self, arm: usize, span: Span) -> HirStmtKind {
        let store = self.segmenter.state_store_at(arm);
        self.segmenter.record_edge(self.header, arm);
        let redispatch = HirStmt::new(HirStmtKind::Continue, span);
        HirStmtKind::Block(HirBlock::new(vec![store, redispatch], span))
    }
}

impl HirVisitMut for LoopJumps<'_, '_> {
    // Two statements jump and a loop keeps its own jumps; every other kind is
    // only a way down to them.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        match &stmt.kind {
            HirStmtKind::Break => stmt.kind = self.jump_to(self.after, stmt.span),
            HirStmtKind::Continue => stmt.kind = self.jump_to(self.header, stmt.span),
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_) => {}
            _ => walk_hir_stmt_mut(self, stmt),
        }
    }
}

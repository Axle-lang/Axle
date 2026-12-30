//! The loops: what each part of a header owes, and the order the walk reads them in.
//!
//! Every part of a header but the init runs once a turn with the owned locals live, so a
//! raising call in it carries their release on its unwind edge.
//!
//! Entry: a loop statement as `walk::stmt` meets it. Exit: the loop, its body rewritten
//! in a frame of its own, behind whatever has to run ahead of it.

use axle_diagnostics::Span;

use axle_hir::stmt::{
    HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirStmt, HirStmtKind, HirWhileStmt,
};
use axle_hir::visitor;

use super::walker::Walker;

impl Walker<'_> {
    pub(super) fn handle_while(
        &mut self,
        mut loop_stmt: HirWhileStmt,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        self.stamp_throwing_calls(&loop_stmt.condition, span);
        self.walk_loop_body(&mut loop_stmt.body);
        out.push(HirStmt::new(HirStmtKind::While(loop_stmt), span));
    }

    pub(super) fn handle_do_while(
        &mut self,
        mut loop_stmt: HirDoWhileStmt,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        self.stamp_throwing_calls(&loop_stmt.condition, span);
        self.walk_loop_body(&mut loop_stmt.body);
        out.push(HirStmt::new(HirStmtKind::DoWhile(loop_stmt), span));
    }

    pub(super) fn handle_for_of(
        &mut self,
        mut loop_stmt: HirForOfStmt,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        self.stamp_throwing_calls(&loop_stmt.iterable, span);
        self.walk_loop_body(&mut loop_stmt.body);
        out.push(HirStmt::new(HirStmtKind::ForOf(loop_stmt), span));
    }

    /// The init is read in the enclosing frame, since its binding lives across every turn.
    /// The update is read once the body's frame has closed: a `break` written in it leaves
    /// the loop around this one, and owes that loop's releases.
    pub(super) fn handle_for(
        &mut self,
        mut loop_stmt: HirForLoopStmt,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let header = loop_stmt.header_local();
        loop_stmt.init = loop_stmt
            .init
            .take()
            .and_then(|init| self.handle_loop_init(*init, out));
        self.hold_apart_ahead_of_for(&loop_stmt, header, span, out);

        if let Some(condition) = &mut loop_stmt.condition {
            self.reach_read_expr(condition);
            self.stamp_throwing_calls(condition, span);
        }
        if let Some(update) = &loop_stmt.update {
            self.stamp_throwing_calls(update, span);
        }

        self.walk_loop_body(&mut loop_stmt.body);
        if let Some(update) = &mut loop_stmt.update {
            self.reach_discarded_expr(update);
        }
        out.push(HirStmt::new(HirStmtKind::ForLoop(loop_stmt), span));
    }

    /// Walk the init of a `for`, and return what its header keeps.
    ///
    /// The header holds one statement. A declaration stays in it, and what the
    /// walk adds after it is its drop flag, which must exist before the loop for
    /// every exit to read it. Anything else names nothing the loop scopes, so it
    /// runs ahead of the loop whole, with the releases written around it.
    ///
    /// A block in value position there holds bindings of its own, which only the visit
    /// ahead of the statement reaches.
    fn handle_loop_init(
        &mut self,
        mut init: HirStmt,
        out: &mut Vec<HirStmt>,
    ) -> Option<Box<HirStmt>> {
        self.reaching_value_blocks(|walker| {
            visitor::rewrite_value_blocks_in_stmt(walker, &mut init);
        });
        let declares = matches!(init.kind, HirStmtKind::VariableDecl(_));
        let mut walked = Vec::new();
        self.handle_stmt(init, &mut walked);

        let mut walked = walked.into_iter();
        let kept = match declares {
            true => walked.next().map(Box::new),
            false => None,
        };
        out.extend(walked);
        kept
    }
}

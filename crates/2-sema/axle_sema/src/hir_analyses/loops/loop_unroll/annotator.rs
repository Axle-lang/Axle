//! The walk that stamps `meta.unroll_directive` on every loop statement.
//!
//! Entry: any HIR program. Exit: each `while`, `do-while`, C-style `for` and
//! `for-of` carries the verdict of its ladder in [`super::decide`], and the
//! decision journal holds one line per loop.

use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirLoopMut, HirProgram, HirStmt,
    HirWhileStmt,
};

use super::decide::{decide_for_with_induction, decide_no_induction};

/// Walk every function body and stamp `meta.unroll_directive` on
/// each loop statement.
pub(crate) fn run(program: &mut HirProgram) {
    let mut annotator = LoopAnnotator;
    for f in program.functions.iter_mut() {
        annotator.visit_block(&mut f.body);
    }
}

struct LoopAnnotator;

impl LoopAnnotator {
    /// Stamp one loop; the four shapes are enumerated by [`HirLoopMut`], so a
    /// new loop kind breaks the build here.
    fn stamp(loop_stmt: HirLoopMut<'_>) {
        match loop_stmt {
            HirLoopMut::While(w) => Self::stamp_while(w),
            HirLoopMut::DoWhile(dw) => Self::stamp_do_while(dw),
            HirLoopMut::For(fl) => Self::stamp_c_style_for(fl),
            HirLoopMut::ForOf(fo) => Self::stamp_for_of(fo),
        }
    }

    fn stamp_while(w: &mut HirWhileStmt) {
        w.meta.unroll_directive = decide_no_induction(&w.meta, &w.body).file(Some(w.condition.id));
    }

    fn stamp_do_while(dw: &mut HirDoWhileStmt) {
        dw.meta.unroll_directive =
            decide_no_induction(&dw.meta, &dw.body).file(Some(dw.condition.id));
    }

    /// A C-style `for` has no for-of induction local, so the random-access
    /// boost never applies; the strided-scatter shape does not need one and
    /// still runs.
    ///
    /// `for (;;)` carries neither a condition nor an update, and a fabricated
    /// id would point the reader at somebody else's node.
    fn stamp_c_style_for(fl: &mut HirForLoopStmt) {
        let node = fl
            .condition
            .as_ref()
            .map(|c| c.id)
            .or_else(|| fl.update.as_ref().map(|u| u.id));
        fl.meta.unroll_directive = decide_no_induction(&fl.meta, &fl.body).file(node);
    }

    /// Only a single-binding pattern names an induction local; a destructuring
    /// pattern binds several and none of them is the index.
    fn stamp_for_of(fo: &mut HirForOfStmt) {
        let induction = match &fo.pattern {
            HirForPattern::Identifier(id) => Some(*id),
            HirForPattern::Destructure(_) => None,
        };
        fo.meta.unroll_directive =
            decide_for_with_induction(&fo.meta, &fo.iterable, &fo.body, induction)
                .file(Some(fo.iterable.id));
    }
}

impl HirVisitMut for LoopAnnotator {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let Some(loop_stmt) = stmt.kind.as_loop_mut() {
            Self::stamp(loop_stmt);
        }
        // Canonical descent stamps every nested loop — loop bodies,
        // branch arms, and loops in block-expression tail positions.
        walk_hir_stmt_mut(self, stmt);
    }
}

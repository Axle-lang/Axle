//! Counts the loops a function holds after the vectoriser ran, by kind, for the
//! `autovec_*` suites. One walk, so a suite asserts on the shape and never
//! carries its own visitor.
//!
//! A `for` loop is a vector loop the rewrite built; a `for … of` is the scalar
//! remainder or the source loop kept whole, since a source written with
//! `for … of` alone holds no `for`.

use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::analyze_code;

/// The loops of one function, by kind.
#[derive(Default)]
pub(super) struct LoopCounts {
    /// `for` loops: the vector loops the rewrite built.
    pub(super) vector: usize,
    /// `for … of` loops: the remainder, or the source loop kept behind a test.
    pub(super) scalar: usize,
}

impl HirVisit for LoopCounts {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::ForLoop(_) => self.vector += 1,
            HirStmtKind::ForOf(_) => self.scalar += 1,
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The loops `source` leaves in its function `name`.
pub(super) fn loop_counts_in(source: &str, name: &str) -> LoopCounts {
    let program = analyze_code(source).expect("the fixture compiles");
    let function = program
        .functions
        .iter()
        .find(|f| f.name == name)
        .expect("the fixture declares the function");
    let mut counts = LoopCounts::default();
    counts.visit_block(&function.body);
    counts
}

/// The vector loops `source` leaves in its function `name`.
pub(super) fn vector_loops_in(source: &str, name: &str) -> usize {
    loop_counts_in(source, name).vector
}

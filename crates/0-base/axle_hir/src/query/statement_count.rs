//! How many statements a block holds, at every depth.
//!
//! A property of the block, not of an analysis: two analyses asking a body's
//! size must get one answer. When the count and a threshold it feeds are read
//! in two places, the two can disagree about what a body costs while both look
//! right.
//!
//! Entry: any block. Exit: a count, nothing else.

use crate::stmt::{HirBlock, HirStmt};
use crate::visitor::{self, HirVisit};

impl HirBlock {
    /// Statements at **every nesting depth** — a loop body, both `if` arms and a
    /// nested block all count. Rides [`HirVisit`], so a new `HirStmtKind` is
    /// counted without anyone editing this (CONV-028).
    pub fn stmt_count(&self) -> usize {
        struct Counter {
            count: usize,
        }
        impl HirVisit for Counter {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                self.count += 1;
                visitor::walk_hir_stmt(self, stmt);
            }
        }
        let mut counter = Counter { count: 0 };
        visitor::walk_hir_block(&mut counter, self);
        counter.count
    }
}

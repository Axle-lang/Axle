//! The fill written as one bulk copy: `buffer[0..count] = source[0..count]`,
//! which is what `array_idioms` makes of a loop copying cell by cell.
//!
//! The copy writes its whole range or aborts on a source too short, so the
//! range alone proves the cover: there is no body to examine.

use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::target::FillTarget;

impl FillTarget {
    /// `true` when `stmt` copies another array over every cell of the buffer.
    pub(super) fn is_filled_by_bulk_copy(self, stmt: &HirStmt) -> bool {
        let HirStmtKind::ArrayCopy(copy) = &stmt.kind else {
            return false;
        };
        let reads_the_buffer = [&copy.src, &copy.range.lo, &copy.range.hi]
            .into_iter()
            .any(|read| read.mentions_local(self.local));

        copy.dst.peel_casts().is_local(self.local)
            && self.count.is_covered_by(&copy.range)
            && !reads_the_buffer
    }
}

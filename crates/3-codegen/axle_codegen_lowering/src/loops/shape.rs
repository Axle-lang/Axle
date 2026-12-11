//! Which kind of loop is being lowered, and what its blocks are called.
//!
//! The shape is the one axis the shared loop plumbing varies on: where the
//! condition is tested and where `continue` lands. Every other loop fact is a
//! stamped field read elsewhere.

use crate::labels;

/// Which kind of loop is being lowered: where the condition lives and where
/// `continue` branches.
#[derive(Clone, Copy, Debug)]
pub(super) enum LoopShape {
    /// `while (cond) { body }` — condition in the header block;
    /// `continue` branches to the header.
    While,
    /// `do { body } while (cond)` — body first, condition after;
    /// `continue` branches to the condition block.
    DoWhile,
    /// `for (init; cond; update) { body }` — init before the
    /// header, condition in the header, optional update block;
    /// `continue` branches to the update block (or header if
    /// there is no update).
    For,
}

impl LoopShape {
    /// The labels of the header, body and exit blocks, in that order. A
    /// `do-while` names its header the condition block, since the body runs
    /// first.
    pub(super) fn block_labels(self) -> (&'static str, &'static str, &'static str) {
        match self {
            LoopShape::While => (
                labels::LL_WHILE_HEADER,
                labels::LL_WHILE_BODY,
                labels::LL_WHILE_EXIT,
            ),
            LoopShape::DoWhile => (labels::LL_DO_COND, labels::LL_DO_BODY, labels::LL_DO_EXIT),
            LoopShape::For => (
                labels::LL_FOR_HEADER,
                labels::LL_FOR_BODY,
                labels::LL_FOR_EXIT,
            ),
        }
    }
}

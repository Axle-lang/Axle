//! [`LoopSkeleton`] — the blocks a source-level loop runs through, appended
//! in source order before any is filled.
//!
//! Unlike [`CountedLoop`](crate::regions::CountedLoop) this region owns no
//! counter, no latch and no branch: a `while`, a `do-while`, a `for` and a
//! range loop each wire their own edges, and what they share is the order the
//! blocks exist in. Appending each block when its predecessor wants it would
//! order them by emission instead of by source, which reads as a different
//! loop in the dumped IR.

use crate::builder::{FnBuilder, IrResult};
use crate::ir::Block;

/// The refusal of an open on a block that already ends.
const OPEN_ON_TERMINATED_BLOCK: &str = "a loop skeleton opened on an already-terminated block";

/// The names of the blocks a [`LoopSkeleton`] appends.
pub struct LoopSkeletonLabels<'a> {
    /// Names the block holding the condition.
    pub header: &'a str,
    /// Names the block holding one iteration's statements.
    pub body: &'a str,
    /// Names the dedicated update block, or `None` when the loop has none: an
    /// empty one would cost a branch the latch takes and `simplifycfg` removes.
    pub update: Option<&'a str>,
    /// Names the block that follows the loop.
    pub exit: &'a str,
}

/// The blocks of an opened loop, none of them positioned on or terminated.
pub struct LoopSkeleton<'ctx> {
    /// Holds the condition.
    pub header: Block<'ctx>,
    /// One iteration's statements.
    pub body: Block<'ctx>,
    /// The dedicated update block, when the labels named one.
    pub update: Option<Block<'ctx>>,
    /// Where `break` branches and the builder lands once the loop is closed.
    pub exit: Block<'ctx>,
}

impl<'ctx> LoopSkeleton<'ctx> {
    /// Append the blocks, in the order header, body, update, exit.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError) when the builder sits on a block
    /// that already has a terminator, or on no function at all. Both are
    /// refused before the first block is appended, so a refused open leaves the
    /// function as it found it.
    pub fn open(fb: &FnBuilder<'ctx, '_>, labels: LoopSkeletonLabels<'_>) -> IrResult<Self> {
        fb.require_open_block_for(OPEN_ON_TERMINATED_BLOCK)?;
        let function = fb.current_function()?;
        let header = fb.append_in(function, labels.header);
        let body = fb.append_in(function, labels.body);
        let update = labels.update.map(|label| fb.append_in(function, label));
        let exit = fb.append_in(function, labels.exit);
        Ok(Self {
            header,
            body,
            update,
            exit,
        })
    }
}

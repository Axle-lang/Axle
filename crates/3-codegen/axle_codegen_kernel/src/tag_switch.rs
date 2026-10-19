//! [`TagSwitch`] — the `n`-way branch on an integer tag, as blocks and a
//! `switch`.
//!
//! The blocks are appended before the switch exists and the switch is emitted
//! after the last case is filled, so the entry block has to be left and
//! returned to. That is the step a hand-rolled copy forgets, and the one that
//! produces a `switch` with the wrong predecessor or a case with no terminator.
//! [`CondBranch`](crate::regions::CondBranch) is the two-way sibling and
//! [`CountedLoop`](crate::regions::CountedLoop) the `0..bound` one; all three follow the
//! same `open` / fill / `close` shape.
//!
//! The tag constants stay the caller's — only it knows whether a case is a
//! discriminant, a class id or an exception tag — and so does the default arm.

use crate::builder::{FnBuilder, Int, IrError, IrResult};
use crate::ir::Block;

/// The builder sits in no block, so there is nowhere to emit the `switch`.
const NO_INSERT_BLOCK: &str = "TagSwitch::open: the builder is in no block";

/// The blocks a [`TagSwitch`] appends, named.
pub struct TagSwitchLabels<'a> {
    /// Base name for each case block; the arm's index is appended, so they read
    /// `case.0`, `case.1`, … in the order they were opened.
    pub case: &'a str,
    /// Reached by every case, and where the builder is left at the close.
    pub cont: &'a str,
}

/// An open tag switch: the continuation exists, the entry block is remembered,
/// and each [`Self::arm`] appends a case block and positions the builder in it.
///
/// Dropping one leaves the entry branching nowhere and every case without its
/// `switch` — what the `#[must_use]` is for.
#[must_use = "an open tag switch has emitted no `switch`; close it so the \
              entry block reaches the cases and the builder reaches `cont`"]
pub struct TagSwitch<'ctx> {
    /// The block the `switch` is emitted into — the one the builder sat in at
    /// [`Self::open`].
    entry: Block<'ctx>,
    /// Where every case branches, and where the builder ends up.
    cont: Block<'ctx>,
    /// The scrutinee the `switch` reads.
    tag: Int<'ctx>,
    /// `(tag constant, block)` in the order the arms were opened.
    cases: Vec<(Int<'ctx>, Block<'ctx>)>,
    /// Base name for a case block; the arm index is appended.
    case_label: String,
}

impl<'ctx> TagSwitch<'ctx> {
    /// Open a switch on `tag`, appending the continuation block.
    ///
    /// The builder stays in the block that will hold the `switch`, so a caller
    /// may still emit into it before the first arm.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the builder sits in no
    /// function or in no block.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        tag: Int<'ctx>,
        labels: TagSwitchLabels<'_>,
    ) -> IrResult<Self> {
        let function = fb.current_function()?;
        let entry = fb
            .insert_block()
            .ok_or_else(|| IrError::shape(NO_INSERT_BLOCK))?;
        let cont = fb.append_in(function, labels.cont);
        Ok(Self {
            entry,
            cont,
            tag,
            cases: Vec::new(),
            case_label: labels.case.to_string(),
        })
    }

    /// Append a case block for `tag_value` and position the builder in it.
    ///
    /// The caller emits the case's work and may terminate it however it likes.
    /// What it does not have to do is reach the continuation: [`Self::arm`] and
    /// [`Self::close`] add that branch when the block is still open.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the builder sits in no
    /// function.
    pub fn arm(&mut self, fb: &FnBuilder<'ctx, '_>, tag_value: Int<'ctx>) -> IrResult<()> {
        let label = format!("{}.{}", self.case_label, self.cases.len());
        self.arm_named(fb, tag_value, &label)
    }

    /// [`Self::arm`] with the case block's name chosen by the caller, for a
    /// switch whose cases are known by something steadier than their position —
    /// a selector the IR should name the same whichever order the arms open in.
    ///
    /// # Errors
    /// As [`Self::arm`].
    pub fn arm_named(
        &mut self,
        fb: &FnBuilder<'ctx, '_>,
        tag_value: Int<'ctx>,
        label: &str,
    ) -> IrResult<()> {
        self.seal_open_case(fb)?;
        let function = fb.current_function()?;
        let block = fb.append_in(function, label);
        self.cases.push((tag_value, block));
        fb.position(block);
        Ok(())
    }

    /// The continuation block — for a case that wants to reach it early, or a
    /// caller that needs to name it as a `phi` predecessor.
    pub fn cont(&self) -> Block<'ctx> {
        self.cont
    }

    /// Emit the `switch` in the entry block and leave the builder at the
    /// continuation.
    ///
    /// `default` is where a tag matching no case goes; passing the
    /// continuation is the "nothing to do" answer, and any other block is a
    /// refusal the caller emits itself.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the block the region
    /// opened from was terminated before the switch could be emitted into it —
    /// the caller ended its entry block after [`Self::open`], and the cases
    /// have no reachable predecessor.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>, default: Block<'ctx>) -> IrResult<()> {
        self.seal_open_case(fb)?;
        fb.position(self.entry);
        fb.switch(self.tag, default, &self.cases)?;
        fb.position(self.cont);
        Ok(())
    }

    /// Branch the case the builder currently sits in to the continuation,
    /// unless it terminated itself. Called before each new arm and before the
    /// switch, so no case is left without a terminator.
    ///
    /// [`FnBuilder::branch_to`] seals the block the builder **currently** sits
    /// in, not the one [`Self::arm`] appended: a case body may open control flow
    /// of its own and end elsewhere. `cases.is_empty()` is exact for "no arm
    /// opened", so the entry block is never sealed this way — it takes the
    /// `switch` instead.
    fn seal_open_case(&self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        if self.cases.is_empty() {
            return Ok(());
        }
        fb.branch_to(self.cont)?;
        Ok(())
    }
}

//! [`TagSwitch`] — an `n`-way branch on an integer tag, as blocks and a
//! `switch`, with no HIR in sight.
//!
//! The shape is the same one every tag dispatch needs: a block per case, the
//! builder positioned in each to emit its work, a branch to the continuation,
//! and a `switch` at the end keyed on the constants the cases answered to. The
//! blocks are appended before the switch exists and the switch is emitted
//! after the last case is filled, so the entry block has to be left and
//! returned to — which is the step a hand-rolled copy forgets, and the one
//! that produces a `switch` with the wrong predecessor or a case block with no
//! terminator.
//!
//! [`CountedLoop`](crate::counted_loop::CountedLoop) is the sibling for the
//! `0..bound` walk, and this follows its shape deliberately: `open`, fill,
//! `close`, with the builder left somewhere useful at each step.
//!
//! # What the caller keeps
//!
//! The tag constants. They are the caller's because only it knows what a case
//! *means* — a discriminant, a class id, an exception tag — and the kernel
//! would have to invent a vocabulary to hold them. What the kernel keeps is
//! the bookkeeping: which blocks exist, which one the builder sits in, that
//! every case reaches the continuation, and that the switch is emitted from
//! the block that dominates them all.

use crate::builder::{FnBuilder, IrError, IrResult};
use inkwell::basic_block::BasicBlock;
use inkwell::values::IntValue;

/// The builder sits in no block, so there is nowhere to emit the `switch`.
const NO_INSERT_BLOCK: &str = "TagSwitch::open: the builder is in no block";

/// The labels a [`TagSwitch`] gives the blocks it appends.
///
/// A struct rather than two positionals of one type: at a call site nothing
/// would catch a transposed pair, and the two names land in the IR a reader is
/// looking at.
pub struct TagSwitchLabels<'a> {
    /// Base name for each case block; the arm's index is appended, so the
    /// blocks read `case.0`, `case.1`, … in the order they were opened.
    pub case: &'a str,
    /// Names the block every case branches to, and where the builder is left
    /// after [`TagSwitch::close`].
    pub cont: &'a str,
}

/// An open tag switch: the continuation exists, the entry block is remembered,
/// and each [`Self::arm`] appends a case block and positions the builder in
/// it.
///
/// Dropping one without closing leaves the entry block branching nowhere and
/// every case block without its `switch` — invalid IR that `verify()` reports
/// far from here, which is what the `#[must_use]` is for.
#[must_use = "an open tag switch has emitted no `switch`; close it so the \
              entry block reaches the cases and the builder reaches `cont`"]
pub struct TagSwitch<'ctx> {
    /// The block the `switch` is emitted into — the one the builder sat in at
    /// [`Self::open`].
    entry: BasicBlock<'ctx>,
    /// Where every case branches, and where the builder ends up.
    cont: BasicBlock<'ctx>,
    /// The scrutinee the `switch` reads.
    tag: IntValue<'ctx>,
    /// `(tag constant, block)` in the order the arms were opened.
    cases: Vec<(IntValue<'ctx>, BasicBlock<'ctx>)>,
    /// Base name for a case block; the arm index is appended.
    case_label: String,
}

impl<'ctx> TagSwitch<'ctx> {
    /// Open a switch on `tag`, appending the continuation block.
    ///
    /// The builder stays where it is — in the block that will hold the
    /// `switch` — so a caller may still emit into it before the first arm.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::builder::IrError) when the builder sits in no
    /// function or in no block.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        tag: IntValue<'ctx>,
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
    /// The block is empty; the caller emits the case's work and may terminate
    /// it however it likes — a `return`, a `throw`, a branch of its own. What
    /// it does not have to do is remember to reach the continuation:
    /// [`Self::arm`] and [`Self::close`] add that branch when the block is
    /// still open.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::builder::IrError) when the builder sits in no
    /// function.
    pub fn arm(&mut self, fb: &FnBuilder<'ctx, '_>, tag_value: IntValue<'ctx>) -> IrResult<()> {
        self.seal_open_case(fb)?;
        let function = fb.current_function()?;
        let label = format!("{}.{}", self.case_label, self.cases.len());
        let block = fb.append_in(function, &label);
        self.cases.push((tag_value, block));
        fb.position(block);
        Ok(())
    }

    /// The continuation block — for a case that wants to reach it early, or a
    /// caller that needs to name it as a `phi` predecessor.
    pub fn cont(&self) -> BasicBlock<'ctx> {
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
    /// [`IrError::Shape`](crate::builder::IrError) when the block the region
    /// opened from was terminated before the switch could be emitted into it —
    /// the caller ended its entry block after [`Self::open`], and the cases
    /// have no reachable predecessor. Otherwise propagates an inkwell builder
    /// error from the branch or the switch.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>, default: BasicBlock<'ctx>) -> IrResult<()> {
        self.seal_open_case(fb)?;
        fb.position(self.entry);
        fb.switch(self.tag, default, &self.cases)?;
        fb.position(self.cont);
        Ok(())
    }

    /// Branch the case the builder currently sits in to the continuation,
    /// unless it terminated itself.
    ///
    /// Called before opening the next arm and before emitting the switch, so a
    /// case block cannot be left without a terminator whichever way the caller
    /// leaves it.
    ///
    /// It seals the block the builder **currently** sits in, not the block
    /// [`Self::arm`] appended, and that difference is the contract: a case
    /// body may open control flow of its own — a null guard, a nested
    /// diamond — and end somewhere else entirely. Sealing the arm block would
    /// then emit a second terminator into a block the body already branched
    /// out of, while the block the body actually ends in would be left open.
    /// `cases.is_empty()` is exact for "no arm has been opened", so the entry
    /// block is never sealed this way — it takes the `switch` instead.
    fn seal_open_case(&self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        if self.cases.is_empty() || fb.is_terminated() {
            return Ok(());
        }
        fb.br(self.cont)?;
        Ok(())
    }
}

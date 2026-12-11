//! [`CountedLoop`] — `for i in 0..bound`, as blocks and branches, with no
//! source-language node in sight.
//!
//! The shape is the same one every element walk needs: a counter in a
//! slot, a header that tests it against a bound, a body the caller fills,
//! and a latch that increments and goes back. Five blocks, two branches
//! and an induction variable, all of which read identically whether they
//! are right or inverted — which is the argument for having one copy.
//!
//! The counter slot is the caller's, because where a stack slot is
//! allocated is a rule the codegen owns: a walk may itself run inside a
//! user loop, and only an entry-block alloca survives that without
//! growing the frame once per iteration.
//!
//! The bound's *signedness* is the caller's too, and for the same kind of
//! reason: a count read from a length header is non-negative and compares
//! unsigned, while a bound the back-end derived from a signed source value
//! compares signed. Both are correct for their source and neither is
//! correct for the other's, so the engine takes the answer rather than
//! picking one — an engine that picked would be adopted by half its sites
//! and hand-rolled by the other half.

use crate::builder::{
    expect_int, Addr, FnBuilder, Int, IntCmp, IrError, IrResult, OrderRel, Signedness,
};
use crate::ir::Block;

/// The refusal of an open on a block that already ends.
const OPEN_ON_TERMINATED_BLOCK: &str = "a counted loop opened on an already-terminated block";

/// The labels a [`CountedLoop`] names, one per block and per value it
/// materialises.
///
/// A struct rather than seven positionals: they are all one type, and at
/// a call site nothing would catch a transposed pair.
pub struct CountedLoopLabels<'a> {
    /// Names the block holding the bound test.
    pub header: &'a str,
    /// Names the block the caller emits its work into.
    pub body: &'a str,
    /// Names the latch — where the counter is incremented. Not `cont`: a
    /// `TagSwitch`'s `cont` is past its region, and a loop's latch is inside
    /// one, so sharing the word gets the increment where the exit was meant.
    pub latch: &'a str,
    /// Names the block that follows the loop.
    pub exit: &'a str,
    /// Names the loaded induction variable.
    pub iv: &'a str,
    /// Names the `iv < bound` comparison.
    pub compare: &'a str,
    /// Names the incremented counter.
    pub next: &'a str,
}

/// The counter's slot does not hold the bound's type, so the header would load
/// a width the slot was never sized for — silent with opaque pointers, and a
/// stack overread when the load is the wider of the two.
const SLOT_TYPE_MISMATCH: &str =
    "CountedLoop::open: the counter slot does not hold the bound's type";

/// An open counted loop: the blocks exist, the header tests the bound,
/// and the builder sits in the body with [`Self::iv`] available.
#[must_use = "an open loop leaves the builder in the body; close it to \
              emit the latch and reach the exit"]
pub struct CountedLoop<'ctx, 'a> {
    slot: Addr<'ctx>,
    header: Block<'ctx>,
    latch: Block<'ctx>,
    exit: Block<'ctx>,
    iv: Int<'ctx>,
    next_label: &'a str,
}

impl<'ctx, 'a> CountedLoop<'ctx, 'a> {
    /// Open `for i in 0..bound`, counting in `slot` — which the caller
    /// allocated in the entry block and which this call re-initialises to
    /// zero, so a second entry into the same walk starts over.
    ///
    /// The counter's width is `bound`'s, and `order` says how the header reads
    /// it: a bound from a signed value, or a count read from a length header
    /// that cannot be negative. It is the [`Signedness`] every other comparison
    /// takes — one name for one question, rather than this door's own
    /// two-variant enum for it.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        slot: Addr<'ctx>,
        bound: Int<'ctx>,
        order: Signedness,
        labels: CountedLoopLabels<'a>,
    ) -> IrResult<Self> {
        // The slot and open-block refusals come before the first block is appended.
        // The counter read in the header is refused after the four blocks exist,
        // so an error there leaves them behind.
        let counter_ty = bound.repr();
        if slot.holds() != counter_ty.into() {
            return Err(IrError::shape(SLOT_TYPE_MISMATCH));
        }
        fb.require_open_block(OPEN_ON_TERMINATED_BLOCK)?;
        let function = fb.current_function()?;
        let header = fb.append_in(function, labels.header);
        let body = fb.append_in(function, labels.body);
        let latch = fb.append_in(function, labels.latch);
        let exit = fb.append_in(function, labels.exit);

        fb.store(slot.ptr(), fb.const_exact(counter_ty, 0)?)?;
        fb.br(header)?;

        fb.position(header);
        let iv = expect_int(fb.load_at(slot, labels.iv)?, COUNTER_IS_INT)?;
        let in_range = fb.int_compare(
            IntCmp::ordered(OrderRel::Lt, order),
            iv,
            bound,
            labels.compare,
        )?;
        fb.cond_br(in_range, body, exit)?;

        fb.position(body);
        Ok(Self {
            slot,
            header,
            latch,
            exit,
            iv,
            next_label: labels.next,
        })
    }

    /// The current iteration's counter value, live throughout the body.
    pub fn iv(&self) -> Int<'ctx> {
        self.iv
    }

    /// The latch block. A body that branches away on its own — an inner
    /// guard skipping the rest of an iteration — targets this to rejoin
    /// the loop rather than leaving it.
    pub fn latch(&self) -> Block<'ctx> {
        self.latch
    }

    /// Close the loop: reach the latch, increment, branch back, and leave
    /// the builder at the exit block.
    ///
    /// A body that terminated on its own gets no fall-through branch —
    /// there is no edge left to add.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        fb.branch_to(self.latch)?;
        fb.position(self.latch);
        let one = fb.const_exact(self.iv.repr(), 1)?;
        let next = fb.int_add(self.iv, one, self.next_label)?;
        fb.store_at(self.slot, next)?;
        fb.br(self.header)?;
        fb.position(self.exit);
        Ok(())
    }
}

/// The counter is read back from the slot the caller allocated for it, so
/// a non-integer here means that slot was not the loop's.
const COUNTER_IS_INT: &str = "counted-loop counter slot holds an integer";

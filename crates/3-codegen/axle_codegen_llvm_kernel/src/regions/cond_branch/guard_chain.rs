//! [`GuardChain`] — `n` tests where a failure falls to the next test's block,
//! only the last reaches the miss block, and every hit shares one block.
//!
//! This is the shape of an or-pattern: each branch's sub-pattern may
//! dereference the subject, so it must run only while every earlier branch
//! failed. A boolean fold would evaluate them all in one block. The kernel owns
//! the blocks and the φ; the caller only supplies each predicate.

use crate::builder::sealed::Wraps;
use crate::builder::{expect_int, Cond, FnBuilder, IrResult};
use crate::ir::Block;
use crate::regions::diamond::Diamond;

/// The refusal of a link on a block that already ends: reported before the next test block
/// is appended, so a refused link leaves the function as it found it.
const LINK_ON_TERMINATED_BLOCK: &str = "a guard-chain link on an already-terminated block";

/// The φ joins two predicates, which LLVM types as `i1`.
const JOINED_PREDICATE_IS_I1: &str = "a phi joining two predicates is an i1";

/// The blocks a [`GuardChain`] appends, and the factory naming each test block.
pub struct GuardChainLabels<'a> {
    /// Entered by any test that holds.
    pub hit: &'a str,
    /// Reached when every test failed.
    pub miss: &'a str,
    /// Reached by the hit and miss blocks, where the φ is built.
    pub join: &'a str,
    /// Names the block that tests branch `index` (the second test onward).
    pub test: fn(usize) -> String,
}

/// An open chain: the builder is positioned in the next test's block.
///
/// Dropping one leaves the current block without a terminator, which the
/// `#[must_use]` turns into a compile error.
#[must_use = "an open chain leaves the builder in a test block; call `seal`"]
pub struct GuardChain<'ctx> {
    hit: Block<'ctx>,
    miss: Block<'ctx>,
    join: Block<'ctx>,
    test: fn(usize) -> String,
}

impl<'ctx> GuardChain<'ctx> {
    /// Open the chain. The current block is the first test.
    ///
    /// # Errors
    /// [`crate::builder::IrError::Shape`] when the builder sits in no block.
    pub fn open(fb: &FnBuilder<'ctx, '_>, labels: GuardChainLabels<'_>) -> IrResult<Self> {
        let function = fb.current_function()?;
        Ok(Self {
            hit: fb.append_in(function, labels.hit),
            miss: fb.append_in(function, labels.miss),
            join: fb.append_in(function, labels.join),
            test: labels.test,
        })
    }

    /// Emit one link: `cond ? hit : <the next test>`. Leaves the builder in the
    /// next test's block, which the caller fills with the following predicate.
    ///
    /// # Errors
    /// Propagates the builder's branch error.
    pub fn test(
        &mut self,
        fb: &FnBuilder<'ctx, '_>,
        cond: Cond<'ctx>,
        index: usize,
    ) -> IrResult<()> {
        fb.require_open_block(LINK_ON_TERMINATED_BLOCK)?;
        let function = fb.current_function()?;
        let next = fb.append_in(function, &(self.test)(index));
        fb.cond_br(cond, self.hit, next)?;
        fb.position(next);
        Ok(())
    }

    /// Close the chain: the last fail block branches to `miss`, both sides
    /// reach `join`, and the φ answers `matched` on the hit path and
    /// `unmatched` on the miss path.
    ///
    /// # Errors
    /// Propagates the branch and φ errors, including a miss block that does not
    /// end where it started.
    pub fn seal(
        self,
        fb: &FnBuilder<'ctx, '_>,
        matched: Cond<'ctx>,
        unmatched: Cond<'ctx>,
        phi_label: &str,
    ) -> IrResult<Cond<'ctx>> {
        fb.branch_to(self.miss)?;
        fb.position(self.hit);
        let hit = fb.branch_to_with(self.join, Some(matched.as_int().into()))?;
        fb.position(self.miss);
        let miss = fb.branch_to_with(self.join, Some(unmatched.as_int().into()))?;
        fb.position(self.join);
        let folded = Diamond::seal(fb, fb.bool_type().into(), hit, miss, phi_label)?;
        Ok(Cond::wrap(
            expect_int(folded, JOINED_PREDICATE_IS_I1)?.llvm(),
        ))
    }
}

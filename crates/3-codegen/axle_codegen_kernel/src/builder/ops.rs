//! Leaving a block, and the compares that decide which one is next.
//!
//! `ret`, `switch`, the branch that reports whether it emitted, the φ builders
//! — and the three comparisons, because a compare exists to feed one of them.
//! Everything a block does *inside* itself is elsewhere: `arith`, `bitwise`,
//! `casts`, `memory`, `aggregate`, `atomics`, `calls_emit`.

use inkwell::types::BasicType;
use inkwell::values::{
    BasicValue, BasicValueEnum, FloatValue, InstructionValue, IntValue, PointerValue,
};

use super::PhiSeal;
use super::{
    Block, Cond, FloatCmp, FnBuilder, IntCmp, IrResult, TERMINATED_RET, TERMINATED_SWITCH,
};
use crate::diamond::BranchOutcome;

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Emit a `return value` (or `return void` when `value` is `None`).
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the current block is already terminated
    /// (a second terminator is invalid IR); otherwise propagates an
    /// inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn ret(&self, value: Option<&dyn BasicValue<'ctx>>) -> IrResult<InstructionValue<'ctx>> {
        self.require_open_block(TERMINATED_RET)?;
        Ok(self.builder.build_return(value)?)
    }

    /// Integer comparison. [`IntCmp`] states the relation and, where it
    /// decides the answer, how the operands are read.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_compare(
        &self,
        cmp: IntCmp,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<Cond<'ctx>> {
        Ok(Cond::wrap(self.builder.build_int_compare(
            cmp.to_llvm(),
            lhs,
            rhs,
            name,
        )?))
    }

    /// Pointer comparison `lhs <op> rhs`. LLVM accepts `icmp` directly on
    /// pointer operands (use an eq/ne predicate), sparing a `ptrtoint`
    /// detour when both sides are already pointers.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn ptr_compare(
        &self,
        cmp: IntCmp,
        lhs: PointerValue<'ctx>,
        rhs: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<Cond<'ctx>> {
        Ok(Cond::wrap(self.builder.build_int_compare(
            cmp.to_llvm(),
            lhs,
            rhs,
            name,
        )?))
    }

    /// Stack-allocate a `ty` slot named `name` **at the current insertion
    /// point** — the raw primitive. Crate-private on purpose: an alloca in a
    /// loop body re-allocates a fresh slot per iteration (stack overflow after
    /// ~60k iterations), so the only reachable path for consumers is
    /// [`Self::alloca_in_entry`], which forces entry-block placement. This
    /// exists solely as its building block.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub(crate) fn alloca<T: BasicType<'ctx>>(
        &self,
        ty: T,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        Ok(self.builder.build_alloca(ty, name)?)
    }

    /// Float comparison. [`FloatCmp`] names the source operator and carries
    /// the NaN answer that operator means.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_compare(
        &self,
        cmp: FloatCmp,
        lhs: FloatValue<'ctx>,
        rhs: FloatValue<'ctx>,
        name: &str,
    ) -> IrResult<Cond<'ctx>> {
        Ok(Cond::wrap(self.builder.build_float_compare(
            cmp.to_llvm(),
            lhs,
            rhs,
            name,
        )?))
    }

    /// Emit a `switch` on `value` with the given `(case_value, block)`
    /// arms and an `else_block` default.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the current block is already terminated
    /// (a second terminator is invalid IR); otherwise propagates an
    /// inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub(crate) fn switch(
        &self,
        value: IntValue<'ctx>,
        else_block: Block<'ctx>,
        cases: &[(IntValue<'ctx>, Block<'ctx>)],
    ) -> IrResult<InstructionValue<'ctx>> {
        self.require_open_block(TERMINATED_SWITCH)?;
        let raw: Vec<_> = cases
            .iter()
            .map(|(tag, block)| (*tag, block.raw()))
            .collect();
        Ok(self.builder.build_switch(value, else_block.raw(), &raw)?)
    }

    /// Branch the current block to `dst` and report which block that was, or
    /// `None` when it had already terminated.
    ///
    /// The pair every merge needs: a φ incoming names the block an arm *ends*
    /// in, and an arm that opened control flow of its own does not end where it
    /// started. Reading it from the builder is the only spelling that cannot be
    /// stale; naming the entry block instead is a φ whose incoming is not a
    /// predecessor, which `verify()` reports far from the arm.
    ///
    /// [`crate::regions::CondBranch`], [`crate::regions::FastPath`] and their siblings ride
    /// this; a caller reaching for it directly is holding a shape none of them
    /// model, and tracking the exit block by hand is the part it must not do.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch.
    pub fn branch_to(&self, dst: Block<'ctx>) -> IrResult<Option<Block<'ctx>>> {
        if self.is_terminated() {
            return Ok(None);
        }
        let exit = self.insert_block();
        self.br(dst)?;
        Ok(exit)
    }

    /// [`Self::branch_to`], paired with the value the arm produced.
    ///
    /// A dead arm carries no value, so the value is dropped with the edge
    /// rather than left for each caller to remember.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch. The outcome cannot
    /// be malformed — the value is taken only when the edge is live.
    pub(crate) fn branch_to_with(
        &self,
        dst: Block<'ctx>,
        value: Option<BasicValueEnum<'ctx>>,
    ) -> IrResult<BranchOutcome<'ctx>> {
        let exit = self.branch_to(dst)?;
        BranchOutcome::read(exit.and(value), exit)
    }

    /// Begin a two-phase φ as a [`PhiSeal`](super::PhiSeal) type-state: an empty φ whose
    /// incomings are added later and whose `seal()` refuses a zero-incoming
    /// (invalid-IR) φ, enforcing the "≥1 incoming before use" precondition
    /// structurally rather than leaving it to LLVM's `verify()`. Use
    /// [`Self::phi`] when all incomings are known upfront.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn phi_seal<T: BasicType<'ctx>>(
        &self,
        ty: T,
        name: &str,
    ) -> IrResult<super::PhiSeal<'ctx>> {
        Ok(PhiSeal::new(self.builder.build_phi(ty, name)?))
    }

    // The safe field GEP lives here; general pointer arithmetic is the
    // `unsafe` family in `gep.rs` (inkwell exposes those builders as `unsafe`,
    // and the in-bounds proof stays the caller's).
}

//! [`FnBuilder`] memory / compare / call / cast operations.
//!
//! Second `impl` block for [`super::FnBuilder`] — the store / load /
//! alloca / compare / call / intrinsic / width-cast ops, split from the
//! control-flow core in `mod.rs` and the integer arithmetic in `arith.rs`
//! to keep each file focused. Being a descendant module of the struct's,
//! it reaches the private `ctx` / `builder` fields directly.

use inkwell::types::{BasicType, FloatType, FunctionType, IntType};
use inkwell::values::{
    AggregateValue, AggregateValueEnum, BasicValue, BasicValueEnum, CallSiteValue, FloatValue,
    FunctionValue, InstructionValue, IntMathValue, IntValue, PointerValue,
};
use inkwell::{AtomicOrdering, AtomicRMWBinOp};

use super::PhiSeal;
use super::{
    Block, Cond, FloatCmp, FnBuilder, IntCmp, IrResult, TERMINATED_RET, TERMINATED_SWITCH,
};
use crate::builder::CallArgs;
use crate::diamond::BranchOutcome;

/// How far a fence synchronises.
///
/// A two-variant type rather than the `bool` LLVM's C API takes, because
/// `false` at a call site says nothing about which of the two it selects — and
/// the two differ by whether other threads observe the ordering at all, which
/// is the whole question a fence is emitted to settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncScope {
    /// Ordered against every thread in the system — what a handoff between
    /// threads needs.
    System,
    /// Ordered only against this thread, which constrains the compiler and
    /// costs no barrier instruction.
    SingleThread,
}

impl SyncScope {
    fn is_single_thread(self) -> bool {
        matches!(self, SyncScope::SingleThread)
    }
}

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

    /// Emit a call at the **top of `block`**, wherever the builder currently
    /// sits, and leave the builder where it was.
    ///
    /// For a value that must dominate every use in the function without relying
    /// on a later pass to hoist it: the entry block dominates everything, and a
    /// call placed there is outside every loop by construction. The caller owns
    /// the claim that the callee is safe to run unconditionally — placing it in
    /// the entry block executes it on every path through the function, including
    /// paths that would never have reached the original site.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError) from the call.
    pub fn call_at_top_of(
        &self,
        block: Block<'ctx>,
        function: FunctionValue<'ctx>,
        args: &CallArgs<'ctx>,
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        self.with_position_at_top_of(block, |fb| fb.call(function, args, name))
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

    /// Bitwise `not value`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn not<T: IntMathValue<'ctx>>(&self, value: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_not(value, name)?)
    }

    /// Extract field `index` of the aggregate `agg` (`extractvalue`). Returns
    /// the field as a [`BasicValueEnum`].
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError) (e.g. `index` out of range).
    pub fn extract_value<A: AggregateValue<'ctx>>(
        &self,
        agg: A,
        index: u32,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_extract_value(agg, index, name)?)
    }

    /// Emit an `atomicrmw <op> ptr, value <ordering>`, returning the value
    /// held at `ptr` **before** the operation (LLVM `atomicrmw` yields the
    /// old value). The kernel-guarded read-modify-write: the caller supplies
    /// the target pointer, the integer operand, and the `AtomicRMWBinOp` +
    /// `AtomicOrdering`. The ordering must match the memory contract the
    /// pointed-to location obeys — the kernel takes it verbatim and does not
    /// decide it (an inlined refcount bump, for one, must reuse the exact
    /// ordering its runtime counterpart uses, or a data race results).
    ///
    /// `ptr` must be aligned to `value`'s width and the width a power-of-two
    /// ≥ 8; both are enforced by inkwell and surface as a
    /// [`BuilderError`](inkwell::builder::BuilderError)(inkwell::builder::BuilderError).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError) (an operand width that is not a
    /// power-of-two ≥ 8, or an ordering invalid for a read-modify-write such
    /// as `NotAtomic` / `Unordered`).
    pub fn atomicrmw(
        &self,
        op: AtomicRMWBinOp,
        ptr: PointerValue<'ctx>,
        value: IntValue<'ctx>,
        ordering: AtomicOrdering,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        let old = self.builder.build_atomicrmw(op, ptr, value, ordering)?;
        old.set_name(name);
        Ok(old)
    }

    /// Emit a `fence` with the given ordering and synchronisation scope.
    ///
    /// It takes no name, and that is the point: a fence is void-typed, and
    /// naming a void instruction is invalid IR `module.verify()` rejects. A
    /// parameter whose only legal value is `""` is a trap the door removes
    /// rather than documents.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn fence(
        &self,
        ordering: AtomicOrdering,
        scope: SyncScope,
    ) -> IrResult<InstructionValue<'ctx>> {
        Ok(self
            .builder
            .build_fence(ordering, scope.is_single_thread(), "")?)
    }

    /// Emit `call function(args)` named `name`, returning the call site
    /// (callers read its basic value, or ignore it for a void call).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn call(
        &self,
        function: FunctionValue<'ctx>,
        args: &CallArgs<'ctx>,
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        Ok(self.builder.build_call(function, args.values(), name)?)
    }

    /// Emit an indirect `call` through a function pointer, given the callee's
    /// LLVM `fn_ty` signature. Used for calling a first-class function value
    /// (a lambda / function reference) whose concrete callee is not known at
    /// build time.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn call_indirect(
        &self,
        fn_ty: FunctionType<'ctx>,
        fn_ptr: PointerValue<'ctx>,
        args: &CallArgs<'ctx>,
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        Ok(self
            .builder
            .build_indirect_call(fn_ty, fn_ptr, args.values(), name)?)
    }

    /// Sign-extend (or bit-cast when already wide enough) `value` to
    /// `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_s_extend_or_bit_cast(
        &self,
        value: IntValue<'ctx>,
        ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self
            .builder
            .build_int_s_extend_or_bit_cast(value, ty, name)?)
    }

    /// Zero-extend (or bit-cast) `value` to `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_z_extend_or_bit_cast(
        &self,
        value: IntValue<'ctx>,
        ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self
            .builder
            .build_int_z_extend_or_bit_cast(value, ty, name)?)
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
    /// A dead arm carries no value: `(None, None)` is [`crate::regions::Diamond::seal`]'s
    /// spelling for a branch with nowhere to come from, and pairing here is what
    /// stops each caller from remembering to drop the value itself.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch.
    pub(crate) fn branch_to_with(
        &self,
        dst: Block<'ctx>,
        value: Option<BasicValueEnum<'ctx>>,
    ) -> IrResult<BranchOutcome<'ctx>> {
        let exit = self.branch_to(dst)?;
        Ok((exit.and(value), exit))
    }

    /// Bitwise `lhs ^ rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn xor<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_xor(lhs, rhs, name)?)
    }

    /// Bitwise `lhs | rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn or<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_or(lhs, rhs, name)?)
    }

    /// Truncate `value` to the narrower float type `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_trunc(
        &self,
        value: FloatValue<'ctx>,
        ty: FloatType<'ctx>,
        name: &str,
    ) -> IrResult<FloatValue<'ctx>> {
        Ok(self.builder.build_float_trunc(value, ty, name)?)
    }

    /// Extend `value` to the wider float type `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_ext(
        &self,
        value: FloatValue<'ctx>,
        ty: FloatType<'ctx>,
        name: &str,
    ) -> IrResult<FloatValue<'ctx>> {
        Ok(self.builder.build_float_ext(value, ty, name)?)
    }

    /// Bit-cast `value` to `ty` (no bit reinterpretation cost).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn bit_cast<V: BasicValue<'ctx>, T: BasicType<'ctx>>(
        &self,
        value: V,
        ty: T,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_bit_cast(value, ty, name)?)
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

    /// Insert `value` at field `index` of the aggregate `agg`, named `name`
    /// — the guarded wrapper over `build_insert_value`. Returns an
    /// [`AggregateValueEnum`] (not a [`BasicValueEnum`]); downcast it with
    /// [`super::expect_aggregate_struct`] instead of the panicking
    /// `into_struct_value()`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError) (e.g. `index` out of range for
    /// the aggregate).
    pub fn insert_value<A: AggregateValue<'ctx>, V: BasicValue<'ctx>>(
        &self,
        agg: A,
        value: V,
        index: u32,
        name: &str,
    ) -> IrResult<AggregateValueEnum<'ctx>> {
        Ok(self.builder.build_insert_value(agg, value, index, name)?)
    }

    // The safe field GEP lives here; general pointer arithmetic is the
    // `unsafe` family in `gep.rs` (inkwell exposes those builders as `unsafe`,
    // and the in-bounds proof stays the caller's).
}

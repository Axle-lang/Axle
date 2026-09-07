//! [`FnBuilder`] memory / compare / call / cast operations.
//!
//! Second `impl` block for [`super::FnBuilder`] — the store / load /
//! alloca / compare / call / intrinsic / width-cast ops, split from the
//! control-flow core in `mod.rs` and the integer arithmetic in `arith.rs`
//! to keep each file focused. Being a descendant module of the struct's,
//! it reaches the private `ctx` / `builder` fields directly.

use axle_common::{IntBits, IntKind};
use inkwell::basic_block::BasicBlock;
use inkwell::builder::BuilderError;
use inkwell::types::{
    BasicType, BasicTypeEnum, FloatType, FunctionType, IntType, PointerType, StructType,
};
use inkwell::values::{
    AggregateValue, AggregateValueEnum, BasicMetadataValueEnum, BasicValue, BasicValueEnum,
    CallSiteValue, FloatValue, FunctionValue, GlobalValue, InstructionValue, IntMathValue,
    IntValue, PointerValue,
};
use inkwell::{AddressSpace, AtomicOrdering, AtomicRMWBinOp, FloatPredicate, IntPredicate};

use super::gep::Addr;
use super::{FnBuilder, IrError, IrResult, TERMINATED_RET, TERMINATED_SWITCH};

/// The three ways [`FnBuilder::alloca_in_entry`] cannot find an entry block to
/// place the slot in. Each is a caller that has not positioned the builder
/// inside a function — a fault in the call, not in the assembled IR, which is
/// why they are returned as [`IrError::IllegalArgument`] rather than as a shape
/// violation: the fix is at the call site and nowhere else.
const ALLOCA_NO_BLOCK: &str = "alloca_in_entry: no block is positioned";
/// See [`ALLOCA_NO_BLOCK`].
const ALLOCA_NO_PARENT_FN: &str = "alloca_in_entry: positioned block has no parent function";
/// See [`ALLOCA_NO_BLOCK`].
const ALLOCA_NO_ENTRY: &str = "alloca_in_entry: function has no entry block";

/// The two ways [`FnBuilder::load_unaligned`] cannot state its own alignment.
/// A constant-folded load has no instruction to annotate, and a refused
/// `set_alignment` means the value is not a load at all — either way the
/// emitted load would silently keep the natural alignment it does not have,
/// which is the failure this returns rather than ignores.
const LOAD_NOT_AN_INSTRUCTION: &str =
    "load_unaligned: the load folded to a value, not an instruction";
/// See [`LOAD_NOT_AN_INSTRUCTION`].
const LOAD_ALIGNMENT_REFUSED: &str = "load_unaligned: the emitted instruction refused an alignment";

/// See [`FnBuilder::store_at`].
const STORE_AT_TYPE: &str = "store_at: the value is not what the address holds";

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Store `value` at `ptr`. Returns the store instruction.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn store<V: BasicValue<'ctx>>(
        &self,
        ptr: PointerValue<'ctx>,
        value: V,
    ) -> IrResult<InstructionValue<'ctx>> {
        Ok(self.builder.build_store(ptr, value)?)
    }

    /// Load what `addr` holds.
    ///
    /// The type is the address's, never the caller's, so a read cannot ask for
    /// a width the slot does not have — which `load` cannot refuse, since the
    /// pointer it takes says nothing about its pointee.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn load_at(&self, addr: Addr<'ctx>, name: &str) -> IrResult<BasicValueEnum<'ctx>> {
        self.load(addr.holds(), addr.ptr(), name)
    }

    /// Store `value` at `addr` — refused when it is not what the address holds.
    ///
    /// The refusal is the point, and it is a refusal rather than an adaptation:
    /// a caller holding a value of another shape has a conversion to emit, and
    /// which conversion that is, is a decision about the language. The kernel
    /// guards the shape; it does not decide the meaning.
    ///
    /// # Errors
    /// [`IrError::IllegalArgument`] when `value` is not of the address's type;
    /// otherwise propagates an inkwell [`BuilderError`].
    pub fn store_at<V: BasicValue<'ctx>>(
        &self,
        addr: Addr<'ctx>,
        value: V,
    ) -> IrResult<InstructionValue<'ctx>> {
        let got = value.as_basic_value_enum().get_type();
        if got != addr.holds() {
            return Err(IrError::illegal_argument(
                STORE_AT_TYPE,
                format!("the address holds {}, the value is {got}", addr.holds()),
            ));
        }
        self.store(addr.ptr(), value)
    }

    /// Store `value` into field `index` of `struct_ty` at `base` — checked
    /// against the type that field is declared to hold.
    ///
    /// The check is the whole reason this exists beside [`Self::store`]. A
    /// pointer carries no pointee type, so storing an `i8` into a slot the
    /// struct declares as `{ i1, i8 }` is well-formed IR: it writes one byte at
    /// the field's base and leaves the rest of it holding whatever was there.
    /// LLVM refuses nothing, nothing faults, and the program answers wrongly —
    /// which is the costliest way to be wrong, because only a test that reads
    /// the value back can see it.
    ///
    /// The struct type is already in hand to do the GEP, so the field can be
    /// asked what it expects. A caller that has a value of a different shape
    /// has a conversion to emit first, and that conversion is a decision about
    /// the language, which is why this refuses rather than adapts.
    ///
    /// # Errors
    /// [`IrError::IllegalArgument`] when `index` names no field, or when
    /// `value` is not of the field's type; otherwise propagates the GEP's
    /// error.
    pub fn store_field<V: BasicValue<'ctx>>(
        &self,
        struct_ty: StructType<'ctx>,
        base: PointerValue<'ctx>,
        index: u32,
        value: V,
        name: &str,
    ) -> IrResult<InstructionValue<'ctx>> {
        self.store_at(self.field_addr(struct_ty, base, index, name)?, value)
    }

    /// Emit a `return value` (or `return void` when `value` is `None`).
    ///
    /// # Errors
    /// [`IrError::Shape`] when the current block is already terminated
    /// (a second terminator is invalid IR); otherwise propagates an
    /// inkwell [`BuilderError`].
    pub fn ret(&self, value: Option<&dyn BasicValue<'ctx>>) -> IrResult<InstructionValue<'ctx>> {
        self.require_open_block(TERMINATED_RET)?;
        Ok(self.builder.build_return(value)?)
    }

    /// Integer comparison `lhs <op> rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_compare(
        &self,
        op: IntPredicate,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_compare(op, lhs, rhs, name)?)
    }

    /// Pointer comparison `lhs <op> rhs`. LLVM accepts `icmp` directly on
    /// pointer operands (use an eq/ne predicate), sparing a `ptrtoint`
    /// detour when both sides are already pointers.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn ptr_compare(
        &self,
        op: IntPredicate,
        lhs: PointerValue<'ctx>,
        rhs: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_compare(op, lhs, rhs, name)?)
    }

    /// Stack-allocate a `ty` slot named `name` **at the current insertion
    /// point** — the raw primitive. Crate-private on purpose: an alloca in a
    /// loop body re-allocates a fresh slot per iteration (stack overflow after
    /// ~60k iterations), so the only reachable path for consumers is
    /// [`Self::alloca_in_entry`], which forces entry-block placement. This
    /// exists solely as its building block.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub(crate) fn alloca<T: BasicType<'ctx>>(
        &self,
        ty: T,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        Ok(self.builder.build_alloca(ty, name)?)
    }

    /// Stack-allocate a `ty` slot named `name` at the top of the function's
    /// **entry** block. This builder's own insertion point is untouched —
    /// the alloca is emitted on a detached builder, so the caller resumes
    /// exactly where it stood, mid-block or not (see
    /// [`with_position_at_top_of`](Self::with_position_at_top_of)).
    ///
    /// Every alloca must live in the entry block so `mem2reg` can promote it
    /// and a loop body does not re-allocate a fresh slot per iteration (stack
    /// overflow after ~60k iterations). Routing alloca emission through this
    /// method makes the wrong-block hazard unreachable — the caller never
    /// names a block, so it cannot emit into a loop body by mistake.
    ///
    /// # Errors
    /// [`IrError::Shape`] if no block is positioned or the function has no
    /// entry block; propagates an inkwell [`BuilderError`] from the alloca.
    pub fn alloca_in_entry<T: BasicType<'ctx>>(
        &self,
        ty: T,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        let block = self.insert_block().ok_or_else(|| {
            IrError::illegal_argument(
                ALLOCA_NO_BLOCK,
                "the builder is not positioned inside a function",
            )
        })?;
        let function = block.get_parent().ok_or_else(|| {
            IrError::illegal_argument(
                ALLOCA_NO_PARENT_FN,
                "the builder is not positioned inside a function",
            )
        })?;
        let entry = function.get_first_basic_block().ok_or_else(|| {
            IrError::illegal_argument(
                ALLOCA_NO_ENTRY,
                "the builder is not positioned inside a function",
            )
        })?;
        self.with_position_at_top_of(entry, |fb| fb.alloca(ty, name))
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
    /// Propagates an inkwell [`BuilderError`] from the call.
    pub fn call_at_top_of(
        &self,
        block: BasicBlock<'ctx>,
        function: FunctionValue<'ctx>,
        args: &[BasicMetadataValueEnum<'ctx>],
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        self.with_position_at_top_of(block, |fb| fb.call(function, args, name))
    }

    /// Load a `pointee_ty` value from `ptr`. Plain load — callers that
    /// need TBAA / `!align` / `!noundef` metadata use the codegen-side
    /// `typed_load` instead (it reads codegen state the kernel can't see).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn load<T: BasicType<'ctx>>(
        &self,
        pointee_ty: T,
        ptr: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_load(pointee_ty, ptr, name)?)
    }

    /// Load a `pointee_ty` value from an address with **no alignment
    /// guarantee** — byte alignment, which every address satisfies.
    ///
    /// A plain [`Self::load`] carries the pointee type's natural alignment, and
    /// that is a promise about the address, not a description of it: reading a
    /// 64-bit word from an arbitrary byte offset into a buffer is legal only as
    /// an unaligned load. On the targets Axle emits for, the instruction is the
    /// same; what differs is that the optimiser may no longer assume the low
    /// bits are clear, and no sanitiser reports a violation that is not one.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the emitted value is not an instruction the
    /// alignment can be set on; otherwise propagates an inkwell
    /// [`BuilderError`].
    pub fn load_unaligned<T: BasicType<'ctx>>(
        &self,
        pointee_ty: T,
        ptr: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        let loaded = self.builder.build_load(pointee_ty, ptr, name)?;
        let inst = loaded
            .as_instruction_value()
            .ok_or_else(|| IrError::shape(LOAD_NOT_AN_INSTRUCTION))?;
        inst.set_alignment(1)
            .map_err(|_| IrError::shape(LOAD_ALIGNMENT_REFUSED))?;
        Ok(loaded)
    }

    /// GEP the `index`-th field of a `pointee_ty` aggregate at `ptr`
    /// (the safe, in-bounds struct GEP — general pointer arithmetic
    /// stays behind `unsafe` in codegen).
    ///
    /// # Errors
    /// [`IrError::Shape`] naming the structural violation (index out of
    /// range, pointee not a struct); any other cause keeps its original
    /// [`BuilderError`] rather than being masked by a wrong label.
    pub fn struct_gep<T: BasicType<'ctx>>(
        &self,
        pointee_ty: T,
        ptr: PointerValue<'ctx>,
        index: u32,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        self.builder
            .build_struct_gep(pointee_ty, ptr, index, name)
            .map_err(|e| match e {
                BuilderError::GEPIndex => IrError::shape("struct_gep field index out of range"),
                BuilderError::GEPPointee => IrError::shape("struct_gep pointee is not a struct"),
                BuilderError::UnsetPosition
                | BuilderError::AlignmentError(_)
                | BuilderError::ExtractOutOfRange
                | BuilderError::BitwidthError
                | BuilderError::PointeeTypeMismatch
                | BuilderError::NotSameType
                | BuilderError::NotPointerOrInteger
                | BuilderError::CmpxchgOrdering(_)
                | BuilderError::AtomicOrdering(_) => IrError::Builder(e),
            })
    }

    /// Float comparison `lhs <op> rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn float_compare(
        &self,
        op: FloatPredicate,
        lhs: FloatValue<'ctx>,
        rhs: FloatValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_float_compare(op, lhs, rhs, name)?)
    }

    /// Bitwise `not value`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn not<T: IntMathValue<'ctx>>(&self, value: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_not(value, name)?)
    }

    /// Extract field `index` of the aggregate `agg` (`extractvalue`). Returns
    /// the field as a [`BasicValueEnum`].
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`] (e.g. `index` out of range).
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
    /// [`BuilderError`](inkwell::builder::BuilderError).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`] (an operand width that is not a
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

    /// Emit a `fence` with the given atomic ordering. A fence is void-typed,
    /// so `name` must be empty (`""`) — naming a void instruction is invalid
    /// IR that `module.verify()` rejects.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn fence(
        &self,
        ordering: AtomicOrdering,
        is_single_thread: bool,
        name: &str,
    ) -> IrResult<InstructionValue<'ctx>> {
        Ok(self.builder.build_fence(ordering, is_single_thread, name)?)
    }

    /// Emit `call function(args)` named `name`, returning the call site
    /// (callers read its basic value, or ignore it for a void call).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn call(
        &self,
        function: FunctionValue<'ctx>,
        args: &[BasicMetadataValueEnum<'ctx>],
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        Ok(self.builder.build_call(function, args, name)?)
    }

    /// Emit an indirect `call` through a function pointer, given the callee's
    /// LLVM `fn_ty` signature. Used for calling a first-class function value
    /// (a lambda / function reference) whose concrete callee is not known at
    /// build time.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn call_indirect(
        &self,
        fn_ty: FunctionType<'ctx>,
        fn_ptr: PointerValue<'ctx>,
        args: &[BasicMetadataValueEnum<'ctx>],
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        Ok(self
            .builder
            .build_indirect_call(fn_ty, fn_ptr, args, name)?)
    }

    /// `memset(dest, val, size)` with `dest` aligned to `align` bytes.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn memset(
        &self,
        dest: PointerValue<'ctx>,
        align: u32,
        val: IntValue<'ctx>,
        size: IntValue<'ctx>,
    ) -> IrResult<PointerValue<'ctx>> {
        Ok(self.builder.build_memset(dest, align, val, size)?)
    }

    /// `memcpy(dest, src, size)` with the given source/destination byte
    /// alignments.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn memcpy(
        &self,
        dest: PointerValue<'ctx>,
        dest_align: u32,
        src: PointerValue<'ctx>,
        src_align: u32,
        size: IntValue<'ctx>,
    ) -> IrResult<PointerValue<'ctx>> {
        Ok(self
            .builder
            .build_memcpy(dest, dest_align, src, src_align, size)?)
    }

    /// `memmove(dest, src, size)` with the given source/destination byte
    /// alignments. Unlike [`Self::memcpy`], `dest` and `src` may overlap
    /// — `@llvm.memmove` has no no-overlap precondition.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn memmove(
        &self,
        dest: PointerValue<'ctx>,
        dest_align: u32,
        src: PointerValue<'ctx>,
        src_align: u32,
        size: IntValue<'ctx>,
    ) -> IrResult<PointerValue<'ctx>> {
        Ok(self
            .builder
            .build_memmove(dest, dest_align, src, src_align, size)?)
    }

    /// Sign-extend (or bit-cast when already wide enough) `value` to
    /// `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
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
    /// Propagates an inkwell [`BuilderError`].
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
    /// [`IrError::Shape`] when the current block is already terminated
    /// (a second terminator is invalid IR); otherwise propagates an
    /// inkwell [`BuilderError`].
    pub fn switch(
        &self,
        value: IntValue<'ctx>,
        else_block: BasicBlock<'ctx>,
        cases: &[(IntValue<'ctx>, BasicBlock<'ctx>)],
    ) -> IrResult<InstructionValue<'ctx>> {
        self.require_open_block(TERMINATED_SWITCH)?;
        Ok(self.builder.build_switch(value, else_block, cases)?)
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
    /// [`crate::CondBranch`] and its siblings ride this. A site whose shape
    /// they do not model — several tests falling to one shared block — takes it
    /// directly rather than tracking the exit by hand.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch.
    pub fn branch_to(&self, dst: BasicBlock<'ctx>) -> IrResult<Option<BasicBlock<'ctx>>> {
        if self.is_terminated() {
            return Ok(None);
        }
        let exit = self.insert_block();
        self.br(dst)?;
        Ok(exit)
    }

    /// [`Self::branch_to`], paired with the value the arm produced.
    ///
    /// A dead arm carries no value: `(None, None)` is [`crate::Diamond::seal`]'s
    /// spelling for a branch with nowhere to come from, and pairing here is what
    /// stops each caller from remembering to drop the value itself.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch.
    pub fn branch_to_with(
        &self,
        dst: BasicBlock<'ctx>,
        value: Option<BasicValueEnum<'ctx>>,
    ) -> IrResult<crate::diamond::BranchOutcome<'ctx>> {
        let exit = self.branch_to(dst)?;
        Ok((exit.and(value), exit))
    }

    /// Bitwise `lhs ^ rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn xor<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_xor(lhs, rhs, name)?)
    }

    /// Bitwise `lhs | rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn or<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_or(lhs, rhs, name)?)
    }

    /// Truncate `value` to the narrower float type `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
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
    /// Propagates an inkwell [`BuilderError`].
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
    /// Propagates an inkwell [`BuilderError`].
    pub fn bit_cast<V: BasicValue<'ctx>, T: BasicType<'ctx>>(
        &self,
        value: V,
        ty: T,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_bit_cast(value, ty, name)?)
    }

    /// Intern `text` as a global string constant, returning its global.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn global_string_ptr(&self, text: &str, name: &str) -> IrResult<GlobalValue<'ctx>> {
        Ok(self.builder.build_global_string_ptr(text, name)?)
    }

    /// Begin a two-phase φ as a [`PhiSeal`](super::PhiSeal) type-state: an empty φ whose
    /// incomings are added later and whose `seal()` refuses a zero-incoming
    /// (invalid-IR) φ, enforcing the "≥1 incoming before use" precondition
    /// structurally rather than leaving it to LLVM's `verify()`. Use
    /// [`Self::phi`] when all incomings are known upfront.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn phi_seal<T: BasicType<'ctx>>(
        &self,
        ty: T,
        name: &str,
    ) -> IrResult<super::PhiSeal<'ctx>> {
        Ok(super::PhiSeal::new(self.builder.build_phi(ty, name)?))
    }

    /// Insert `value` at field `index` of the aggregate `agg`, named `name`
    /// — the guarded wrapper over `build_insert_value`. Returns an
    /// [`AggregateValueEnum`] (not a [`BasicValueEnum`]); downcast it with
    /// [`super::expect_aggregate_struct`] instead of the panicking
    /// `into_struct_value()`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`] (e.g. `index` out of range for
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

    /// The default opaque LLVM pointer type (`ptr` in textual IR).
    pub fn opaque_ptr_type(&self) -> PointerType<'ctx> {
        self.ctx.ptr_type(AddressSpace::default())
    }

    /// An `i1` constant.
    pub fn const_bool(&self, value: bool) -> IntValue<'ctx> {
        self.ctx.bool_type().const_int(u64::from(value), false)
    }

    /// An `i8` constant carrying the low 8 bits of `v` (sign-extended into
    /// the LLVM constant, so a negative `v` yields the two's-complement `i8`).
    pub fn const_i8(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i8_type(), v as u64, true)
    }

    /// The constant of `kind` denoting `value` — the one place a source
    /// literal stops being a mathematical integer and becomes machine bits.
    ///
    /// A literal is carried at the width it may *denote* (no 64-bit integer
    /// holds both `i64::MIN` and `u64::MAX`), and LLVM wants a constant of the
    /// operand's own width. [`IntKind::wrap`] is what bridges them, and it is
    /// the honest bridge: it is two's-complement reduction, which is exactly
    /// what the hardware does to a value that leaves the window, so a literal
    /// that fits produces itself and one that does not produces the value the
    /// program would compute. Sema range-checks before this point; nothing here
    /// silently accepts what it rejected.
    ///
    /// The `as u64` is safe by construction rather than by hope: `wrap` has
    /// already reduced the value into a window at most 64 bits wide, so the
    /// low 64 bits are the whole of it.
    pub fn const_of_kind(&self, kind: IntKind, value: i128) -> IntValue<'ctx> {
        let ty = self.int_type_of(kind);
        self.const_int_of(ty, kind.wrap(value) as u64, kind.is_signed())
    }

    /// The LLVM integer type `kind` lowers to.
    ///
    /// Width only: LLVM integers carry no signedness, which lives on the
    /// *instructions* (`sdiv`/`udiv`, `sext`/`zext`) rather than on the type.
    pub fn int_type_of(&self, kind: IntKind) -> inkwell::types::IntType<'ctx> {
        match kind.width() {
            IntBits::B8 => self.ctx.i8_type(),
            IntBits::B16 => self.ctx.i16_type(),
            IntBits::B32 => self.ctx.i32_type(),
            IntBits::B64 => self.ctx.i64_type(),
        }
    }

    /// An `i16` constant carrying the low 16 bits of `v` (sign-extended).
    pub fn const_i16(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i16_type(), v as u64, true)
    }

    /// An `i32` constant carrying the low 32 bits of `v` (sign-extended).
    pub fn const_i32(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i32_type(), v as u64, true)
    }

    /// An `i64` constant equal to `v` (sign-extended, which is exact at 64
    /// bits — the value round-trips).
    pub fn const_i64(&self, v: i64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i64_type(), v as u64, true)
    }

    /// An `i64` constant equal to the unsigned `v` (zero-extended, exact at
    /// 64 bits).
    pub fn const_u64(&self, v: u64) -> IntValue<'ctx> {
        self.const_int_of(self.ctx.i64_type(), v, false)
    }

    /// A null opaque pointer (`ptr null` in textual IR).
    pub fn const_null(&self) -> PointerValue<'ctx> {
        self.opaque_ptr_type().const_null()
    }

    /// The all-ones constant of `ty` (`-1` two's-complement, i.e. every bit
    /// set) — the width-agnostic bitmask a caller ANDs / XORs against.
    pub fn const_all_ones(&self, ty: IntType<'ctx>) -> IntValue<'ctx> {
        ty.const_all_ones()
    }

    /// An integer constant of the explicit width `ty` holding `v`; when
    /// `sign_extend` is set, `v`'s high bit is propagated to fill `ty` (the
    /// two's-complement encoding of a negative value narrower than `ty`).
    /// The primitive the width-named helpers above delegate to.
    pub fn const_int_of(&self, ty: IntType<'ctx>, v: u64, sign_extend: bool) -> IntValue<'ctx> {
        ty.const_int(v, sign_extend)
    }

    /// The zero / null value of an LLVM basic type.
    pub fn zero_of(&self, ty: BasicTypeEnum<'ctx>) -> BasicValueEnum<'ctx> {
        match ty {
            BasicTypeEnum::IntType(it) => it.const_zero().into(),
            BasicTypeEnum::FloatType(ft) => ft.const_zero().into(),
            BasicTypeEnum::PointerType(pt) => pt.const_null().into(),
            BasicTypeEnum::ArrayType(at) => at.const_zero().into(),
            BasicTypeEnum::StructType(st) => st.const_zero().into(),
            BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
            BasicTypeEnum::ScalableVectorType(vt) => vt.const_zero().into(),
        }
    }

    // The safe field GEP lives here; general pointer arithmetic is the
    // `unsafe` family in `gep.rs` (inkwell exposes those builders as `unsafe`,
    // and the in-bounds proof stays the caller's).

    /// `true` when `ptr` is null (`ptr == null`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn is_null(&self, ptr: PointerValue<'ctx>, name: &str) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_is_null(ptr, name)?)
    }

    /// `true` when `ptr` is non-null (`ptr != null`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn is_not_null(&self, ptr: PointerValue<'ctx>, name: &str) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_is_not_null(ptr, name)?)
    }
}

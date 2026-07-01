//! [`FnBuilder`] — the HIR-agnostic IR-assembly carrier.
//!
//! Holds the LLVM `Context` and `Builder` and exposes the raw block /
//! branch / φ / memory operations a lowerer needs, named for intent.
//! It borrows the builder immutably, so a lowerer acquires one for a
//! burst of plumbing (`let fb = cg.ir(); fb.append(…); fb.cond_br(…)`)
//! and re-acquires it after any `&mut cg` step (e.g. lowering a
//! sub-expression). It never reads the HIR — the decision *what* to emit
//! is the caller's.

use inkwell::basic_block::BasicBlock;
use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::types::{BasicType, BasicTypeEnum, FloatType, IntType, PointerType};
use inkwell::values::{
    BasicMetadataValueEnum, BasicValue, BasicValueEnum, CallSiteValue, FloatValue, FunctionValue,
    GlobalValue, InstructionValue, IntValue, PhiValue, PointerValue,
};
use inkwell::{AddressSpace, FloatPredicate, IntPredicate};

/// An IR-assembly failure. Either an inkwell builder error (bad
/// positioning, malformed instruction) or a structural violation the
/// caller must surface (a diamond branch that yielded a value with no
/// live exit block). Mapped back to `CodegenError` by one `From` on the
/// codegen side.
#[derive(Debug)]
pub enum IrError {
    /// An underlying inkwell builder error.
    Builder(BuilderError),
    /// A structural invariant the assembly relies on was violated; the
    /// `&'static str` names it for the codegen-side diagnostic.
    Shape(&'static str),
}

impl From<BuilderError> for IrError {
    fn from(e: BuilderError) -> Self {
        IrError::Builder(e)
    }
}

/// Result of an IR-assembly operation.
pub type IrResult<T> = Result<T, IrError>;

/// Carrier over the LLVM context + builder for one function's IR
/// assembly. The "current function" is derived from the builder's
/// insert block, so acquiring a `FnBuilder` is cheap and infallible;
/// only the operations that need a function (e.g. [`FnBuilder::append`])
/// can fail when no block is positioned.
pub struct FnBuilder<'ctx, 'a> {
    ctx: &'ctx Context,
    builder: &'a Builder<'ctx>,
}

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Wrap a context + builder for IR assembly.
    pub fn new(ctx: &'ctx Context, builder: &'a Builder<'ctx>) -> Self {
        Self { ctx, builder }
    }

    /// The function currently being built, from the insert block's
    /// parent.
    ///
    /// # Errors
    /// [`IrError::Shape`] when no block is positioned.
    pub fn current_function(&self) -> IrResult<FunctionValue<'ctx>> {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_parent())
            .ok_or(IrError::Shape("no enclosing function is positioned"))
    }

    /// The block the builder is currently positioned at, if any.
    pub fn insert_block(&self) -> Option<BasicBlock<'ctx>> {
        self.builder.get_insert_block()
    }

    /// `true` when the current block already has a terminator (so a
    /// fall-through branch would be rejected by LLVM).
    pub fn is_terminated(&self) -> bool {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_terminator())
            .is_some()
    }

    /// Append a fresh basic block named `label` to the current function
    /// (derived from the insert block). Use [`Self::append_in`] when the
    /// builder may not be positioned at the target function yet.
    ///
    /// # Errors
    /// [`IrError::Shape`] when no function is positioned.
    pub fn append(&self, label: &str) -> IrResult<BasicBlock<'ctx>> {
        let f = self.current_function()?;
        Ok(self.ctx.append_basic_block(f, label))
    }

    /// Append a fresh basic block named `label` to `function`. Infallible
    /// — the function is explicit, so it needs no positioned insert block
    /// (the direct analogue of inkwell's `context.append_basic_block`).
    pub fn append_in(&self, function: FunctionValue<'ctx>, label: &str) -> BasicBlock<'ctx> {
        self.ctx.append_basic_block(function, label)
    }

    /// Position the builder at the end of `bb`.
    pub fn position(&self, bb: BasicBlock<'ctx>) {
        self.builder.position_at_end(bb);
    }

    /// Emit an unconditional branch to `dst`. Returns the branch
    /// instruction (callers that annotate it — e.g. loop branch weights —
    /// keep it; others discard with `?;`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn br(&self, dst: BasicBlock<'ctx>) -> IrResult<InstructionValue<'ctx>> {
        Ok(self.builder.build_unconditional_branch(dst)?)
    }

    /// Emit a conditional branch on `cond` to `then_bb` / `else_bb`.
    /// Returns the branch instruction (see [`Self::br`]).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn cond_br(
        &self,
        cond: IntValue<'ctx>,
        then_bb: BasicBlock<'ctx>,
        else_bb: BasicBlock<'ctx>,
    ) -> IrResult<InstructionValue<'ctx>> {
        Ok(self
            .builder
            .build_conditional_branch(cond, then_bb, else_bb)?)
    }

    /// Cap the current (unreachable) block with `unreachable`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn unreachable(&self) -> IrResult<()> {
        self.builder.build_unreachable()?;
        Ok(())
    }

    /// Build a φ-node of type `ty` with the given `(value, block)`
    /// incomings, named `label`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn phi(
        &self,
        ty: BasicTypeEnum<'ctx>,
        incomings: &[(BasicValueEnum<'ctx>, BasicBlock<'ctx>)],
        label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        let phi = self.builder.build_phi(ty, label)?;
        let refs: Vec<(&dyn BasicValue<'ctx>, BasicBlock<'ctx>)> = incomings
            .iter()
            .map(|(v, bb)| (v as &dyn BasicValue<'ctx>, *bb))
            .collect();
        phi.add_incoming(&refs);
        Ok(phi.as_basic_value())
    }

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

    /// Emit a `return value` (or `return void` when `value` is `None`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn ret(&self, value: Option<&dyn BasicValue<'ctx>>) -> IrResult<InstructionValue<'ctx>> {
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

    /// Stack-allocate a `ty` slot named `name`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn alloca<T: BasicType<'ctx>>(&self, ty: T, name: &str) -> IrResult<PointerValue<'ctx>> {
        Ok(self.builder.build_alloca(ty, name)?)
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

    /// GEP the `index`-th field of a `pointee_ty` aggregate at `ptr`
    /// (the safe, in-bounds struct GEP — general pointer arithmetic
    /// stays behind `unsafe` in codegen).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`] (e.g. index out of range).
    pub fn struct_gep<T: BasicType<'ctx>>(
        &self,
        pointee_ty: T,
        ptr: PointerValue<'ctx>,
        index: u32,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        self.builder
            .build_struct_gep(pointee_ty, ptr, index, name)
            .map_err(|_| IrError::Shape("struct_gep field index out of range"))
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
    pub fn not(&self, value: IntValue<'ctx>, name: &str) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_not(value, name)?)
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

    /// Position the builder immediately before `instruction`.
    pub fn position_before(&self, instruction: &InstructionValue<'ctx>) {
        self.builder.position_before(instruction);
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
    /// Propagates an inkwell [`BuilderError`].
    pub fn switch(
        &self,
        value: IntValue<'ctx>,
        else_block: BasicBlock<'ctx>,
        cases: &[(IntValue<'ctx>, BasicBlock<'ctx>)],
    ) -> IrResult<InstructionValue<'ctx>> {
        Ok(self.builder.build_switch(value, else_block, cases)?)
    }

    /// Bitwise `lhs ^ rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn xor(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_xor(lhs, rhs, name)?)
    }

    /// Bitwise `lhs | rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn or(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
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

    /// Build an empty φ-node of type `ty`; the caller adds incomings via
    /// [`inkwell::values::PhiValue::add_incoming`]. Use [`Self::phi`] when
    /// all incomings are known upfront.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn phi_node<T: BasicType<'ctx>>(&self, ty: T, name: &str) -> IrResult<PhiValue<'ctx>> {
        Ok(self.builder.build_phi(ty, name)?)
    }

    /// The default opaque LLVM pointer type (`ptr` in textual IR).
    pub fn opaque_ptr_type(&self) -> PointerType<'ctx> {
        self.ctx.ptr_type(AddressSpace::default())
    }

    /// An `i1` constant.
    pub fn const_bool(&self, value: bool) -> IntValue<'ctx> {
        self.ctx.bool_type().const_int(u64::from(value), false)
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
}

//! [`FnBuilder`] value / arithmetic / memory / call operations.
//!
//! Second `impl` block for [`super::FnBuilder`] — the store / load /
//! alloca / compare / cast / call / intrinsic ops, split from the
//! control-flow core in `mod.rs` to keep each file focused. Being a
//! descendant module of the struct's, it reaches the private
//! `ctx` / `builder` fields directly.

use inkwell::basic_block::BasicBlock;
use inkwell::types::{BasicType, BasicTypeEnum, FloatType, IntType, PointerType};
use inkwell::values::{
    BasicMetadataValueEnum, BasicValue, BasicValueEnum, CallSiteValue, FloatValue, FunctionValue,
    GlobalValue, InstructionValue, IntValue, PhiValue, PointerValue,
};
use inkwell::{AddressSpace, FloatPredicate, IntPredicate};

use super::{FnBuilder, IrError, IrResult};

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
    /// Precondition (caller-owned, not assertable at build time): at least
    /// one incoming edge must be added before the block is finalized — a
    /// φ left with zero incomings is invalid IR that only `verify()` flags.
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

    // General GEPs (`build_gep` / `build_in_bounds_gep`) intentionally stay
    // in `axle_codegen`: inkwell exposes them as `unsafe`, which this crate
    // forbids (`#![forbid(unsafe_code)]`). Only the safe `struct_gep` lives
    // here; arbitrary pointer arithmetic keeps its `// SAFETY:` note there.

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

    /// Integer `lhs + rhs` (two's-complement wrapping).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_add(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_add(lhs, rhs, name)?)
    }

    /// Integer `lhs - rhs` (two's-complement wrapping).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_sub(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_sub(lhs, rhs, name)?)
    }

    /// Integer `lhs * rhs` (two's-complement wrapping).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_mul(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_mul(lhs, rhs, name)?)
    }

    /// Integer `lhs + rhs` with `nsw` (no signed wrap): signed overflow is
    /// poison, so an induction variable proven in-range keeps the canonical
    /// shape SCEV / IndVarSimplify expect.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_nsw_add(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_nsw_add(lhs, rhs, name)?)
    }

    /// Bitwise `lhs & rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn and(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_and(lhs, rhs, name)?)
    }

    /// `cond ? then : els` as an SSA `select` (no branch, both arms already
    /// evaluated). `cond` is an `i1`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn select<V: BasicValue<'ctx>>(
        &self,
        cond: IntValue<'ctx>,
        then: V,
        els: V,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_select(cond, then, els, name)?)
    }

    /// Reinterpret `ptr` as the integer type `int_ty` (`ptrtoint`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn ptr_to_int(
        &self,
        ptr: PointerValue<'ctx>,
        int_ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_ptr_to_int(ptr, int_ty, name)?)
    }

    /// Zero-extend `value` to the wider integer type `ty`. Use
    /// [`Self::int_z_extend_or_bit_cast`] when `value` may already be `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_z_extend(
        &self,
        value: IntValue<'ctx>,
        ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_z_extend(value, ty, name)?)
    }

    /// Sign-extend `value` to the wider integer type `ty`. Use
    /// [`Self::int_s_extend_or_bit_cast`] when `value` may already be `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_s_extend(
        &self,
        value: IntValue<'ctx>,
        ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_s_extend(value, ty, name)?)
    }
}

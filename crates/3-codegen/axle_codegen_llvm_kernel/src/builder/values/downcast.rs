//! Typed downcasts from a [`Value`] — the `IrResult` alternative to LLVM's
//! panicking narrowing.
//!
//! A lowerer that knows an operand's LLVM kind states that knowledge as
//! the `invariant` message; a mismatch surfaces as a typed
//! [`IrError::Shape`](crate::ir::IrError::Shape) carrying it, instead of a process abort with no
//! diagnostic. Free functions (not methods): they touch no builder
//! state, only the value.
//!
//! The `expect_*` family shares one contract: the value (or type) is the kind
//! the name says, `invariant` is the expectation the caller holds when it
//! calls, and every other kind answers `Shape(invariant)`. Each member's doc
//! names only what is specific to it.

use inkwell::types::BasicTypeEnum;
use inkwell::values::{AggregateValueEnum, BasicValueEnum, Operand, ValueKind};

use crate::builder::sealed::Wraps;
use crate::builder::{
    ArrayRepr, CallSite, Float, FloatRepr, Instruction, Int, IntRepr, IrError, IrResult, Pointer,
    PointerRepr, Repr, Struct, StructRepr, Value, Vector, VectorRepr,
};

/// Reduce a call site to the value it produced, or `None` for a void call.
///
/// inkwell returns a [`ValueKind`], so every caller that just wants to ask
/// "did this call produce a value?" would otherwise re-spell the same two-arm
/// match. Pair it with an [`expect_int`]-family downcast when the callee's
/// return type is known.
pub fn call_site_basic(site: CallSite<'_>) -> Option<Value<'_>> {
    match site.llvm().try_as_basic_value() {
        ValueKind::Basic(v) => Some(Value::wrap(v)),
        ValueKind::Instruction(_) => None,
    }
}

/// Reduce an instruction operand to the value it names, or `None` when it
/// names a basic block instead.
///
/// The block arm exists because a branch and a φ carry blocks as operands. A
/// caller reading an arithmetic operand never meets one, and says so by
/// treating `None` as "not the operand I was looking for" rather than by a
/// downcast that would panic on it.
pub(crate) fn operand_value(op: Operand<'_>) -> Option<BasicValueEnum<'_>> {
    match op {
        Operand::Value(v) => Some(v),
        Operand::Block(_) => None,
    }
}

/// The instruction that produced `value`, or `None` when it did not come from
/// one — a constant, a parameter, a global.
///
/// Every back-end site that wants to *annotate* a value asks this first: an
/// alignment, a `!range` node, a fast-math flag all live on the instruction,
/// never on the value.
///
/// The match is exhaustive, and that is the whole reason it is here rather
/// than at each site. inkwell puts `as_instruction` on the concrete value
/// types and not on the enum, so a caller writes the dispatch — and the copy
/// that only cared about floats wrote `_ => None`, which is a new
/// `BasicValueEnum` variant silently annotating nothing. One copy with every
/// arm named makes the next variant a build failure instead.
pub fn instruction_of(value: Value<'_>) -> Option<Instruction<'_>> {
    let inst = match value.llvm() {
        BasicValueEnum::IntValue(v) => v.as_instruction(),
        BasicValueEnum::FloatValue(v) => v.as_instruction(),
        BasicValueEnum::PointerValue(v) => v.as_instruction(),
        BasicValueEnum::StructValue(v) => v.as_instruction(),
        BasicValueEnum::ArrayValue(v) => v.as_instruction(),
        BasicValueEnum::VectorValue(v) => v.as_instruction(),
        BasicValueEnum::ScalableVectorValue(v) => v.as_instruction(),
    };
    inst.map(Instruction::wrap)
}

/// `value` as an integer, else `Shape(invariant)`.
pub fn expect_int<'ctx>(value: Value<'ctx>, invariant: &'static str) -> IrResult<Int<'ctx>> {
    match value.llvm() {
        BasicValueEnum::IntValue(v) => Ok(Int::wrap(v)),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::FloatValue(_)
        | BasicValueEnum::PointerValue(_)
        | BasicValueEnum::StructValue(_)
        | BasicValueEnum::VectorValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::shape(invariant)),
    }
}

/// `value` as a float, else `Shape(invariant)`.
pub fn expect_float<'ctx>(value: Value<'ctx>, invariant: &'static str) -> IrResult<Float<'ctx>> {
    match value.llvm() {
        BasicValueEnum::FloatValue(v) => Ok(Float::wrap(v)),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::IntValue(_)
        | BasicValueEnum::PointerValue(_)
        | BasicValueEnum::StructValue(_)
        | BasicValueEnum::VectorValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::shape(invariant)),
    }
}

/// `value` as a pointer, else `Shape(invariant)`.
pub fn expect_ptr<'ctx>(value: Value<'ctx>, invariant: &'static str) -> IrResult<Pointer<'ctx>> {
    match value.llvm() {
        BasicValueEnum::PointerValue(v) => Ok(Pointer::wrap(v)),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::IntValue(_)
        | BasicValueEnum::FloatValue(_)
        | BasicValueEnum::StructValue(_)
        | BasicValueEnum::VectorValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::shape(invariant)),
    }
}

/// `value` as a struct aggregate, else `Shape(invariant)`.
pub fn expect_struct<'ctx>(value: Value<'ctx>, invariant: &'static str) -> IrResult<Struct<'ctx>> {
    match value.llvm() {
        BasicValueEnum::StructValue(v) => Ok(Struct::wrap(v)),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::IntValue(_)
        | BasicValueEnum::FloatValue(_)
        | BasicValueEnum::PointerValue(_)
        | BasicValueEnum::VectorValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::shape(invariant)),
    }
}

/// An [`AggregateValueEnum`] (the result of `build_insert_value` /
/// `build_extract_value`) as a struct, else `Shape(invariant)`. The companion
/// of [`expect_struct`] for the aggregate side, where the value is not a
/// [`BasicValueEnum`].
pub(crate) fn expect_aggregate_struct<'ctx>(
    agg: AggregateValueEnum<'ctx>,
    invariant: &'static str,
) -> IrResult<Struct<'ctx>> {
    match agg {
        AggregateValueEnum::StructValue(v) => Ok(Struct::wrap(v)),
        AggregateValueEnum::ArrayValue(_) => Err(IrError::shape(invariant)),
    }
}

/// `value` as a fixed-width vector, else `Shape(invariant)` — a scalable vector
/// is a distinct kind and is refused too.
pub fn expect_vector<'ctx>(value: Value<'ctx>, invariant: &'static str) -> IrResult<Vector<'ctx>> {
    match value.llvm() {
        BasicValueEnum::VectorValue(v) => Ok(Vector::wrap(v)),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::IntValue(_)
        | BasicValueEnum::FloatValue(_)
        | BasicValueEnum::PointerValue(_)
        | BasicValueEnum::StructValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::shape(invariant)),
    }
}

/// `ty` as an integer type, else `Shape(invariant)` — the type-side twin of
/// [`expect_int`], sparing the panicking `into_int_type()`.
pub fn expect_int_type<'ctx>(ty: Repr<'ctx>, invariant: &'static str) -> IrResult<IntRepr<'ctx>> {
    match ty.llvm() {
        BasicTypeEnum::IntType(t) => Ok(IntRepr::wrap(t)),
        BasicTypeEnum::ArrayType(_)
        | BasicTypeEnum::FloatType(_)
        | BasicTypeEnum::PointerType(_)
        | BasicTypeEnum::StructType(_)
        | BasicTypeEnum::VectorType(_)
        | BasicTypeEnum::ScalableVectorType(_) => Err(IrError::shape(invariant)),
    }
}

/// `ty` as a float type, else `Shape(invariant)` — the type-side twin of
/// [`expect_float`].
pub fn expect_float_type<'ctx>(
    ty: Repr<'ctx>,
    invariant: &'static str,
) -> IrResult<FloatRepr<'ctx>> {
    match ty.llvm() {
        BasicTypeEnum::FloatType(t) => Ok(FloatRepr::wrap(t)),
        BasicTypeEnum::ArrayType(_)
        | BasicTypeEnum::IntType(_)
        | BasicTypeEnum::PointerType(_)
        | BasicTypeEnum::StructType(_)
        | BasicTypeEnum::VectorType(_)
        | BasicTypeEnum::ScalableVectorType(_) => Err(IrError::shape(invariant)),
    }
}

/// `ty` as a pointer type, else `Shape(invariant)` — the type-side twin of
/// [`expect_ptr`].
///
/// No back-end site *demands* a pointer type: the places that ask about one ask
/// as a predicate, which is a filter rather than a refusal. It is exported all
/// the same, because a table with a hole in it is one the next caller reaches
/// around by open-coding the `match` these exist to hold.
pub fn expect_ptr_type<'ctx>(
    ty: Repr<'ctx>,
    invariant: &'static str,
) -> IrResult<PointerRepr<'ctx>> {
    match ty.llvm() {
        BasicTypeEnum::PointerType(t) => Ok(PointerRepr::wrap(t)),
        BasicTypeEnum::ArrayType(_)
        | BasicTypeEnum::IntType(_)
        | BasicTypeEnum::FloatType(_)
        | BasicTypeEnum::StructType(_)
        | BasicTypeEnum::VectorType(_)
        | BasicTypeEnum::ScalableVectorType(_) => Err(IrError::shape(invariant)),
    }
}

/// `ty` as a struct type, else `Shape(invariant)` — the type-side twin of
/// [`expect_struct`].
pub fn expect_struct_type<'ctx>(
    ty: Repr<'ctx>,
    invariant: &'static str,
) -> IrResult<StructRepr<'ctx>> {
    match ty.llvm() {
        BasicTypeEnum::StructType(t) => Ok(StructRepr::wrap(t)),
        BasicTypeEnum::ArrayType(_)
        | BasicTypeEnum::IntType(_)
        | BasicTypeEnum::FloatType(_)
        | BasicTypeEnum::PointerType(_)
        | BasicTypeEnum::VectorType(_)
        | BasicTypeEnum::ScalableVectorType(_) => Err(IrError::shape(invariant)),
    }
}

/// `ty` as a fixed-width vector type, else `Shape(invariant)` — the type-side
/// twin of [`expect_vector`], with the same refusal of a scalable vector.
pub fn expect_vector_type<'ctx>(
    ty: Repr<'ctx>,
    invariant: &'static str,
) -> IrResult<VectorRepr<'ctx>> {
    match ty.llvm() {
        BasicTypeEnum::VectorType(t) => Ok(VectorRepr::wrap(t)),
        BasicTypeEnum::ArrayType(_)
        | BasicTypeEnum::IntType(_)
        | BasicTypeEnum::FloatType(_)
        | BasicTypeEnum::PointerType(_)
        | BasicTypeEnum::StructType(_)
        | BasicTypeEnum::ScalableVectorType(_) => Err(IrError::shape(invariant)),
    }
}

/// `ty` as an array type (`[N x T]`), else `Shape(invariant)` — for where an
/// aggregate is known to be a fixed-length array (an `[a, b, c]` literal's
/// inline storage).
pub fn expect_array_type<'ctx>(
    ty: Repr<'ctx>,
    invariant: &'static str,
) -> IrResult<ArrayRepr<'ctx>> {
    match ty.llvm() {
        BasicTypeEnum::ArrayType(t) => Ok(ArrayRepr::wrap(t)),
        BasicTypeEnum::IntType(_)
        | BasicTypeEnum::FloatType(_)
        | BasicTypeEnum::PointerType(_)
        | BasicTypeEnum::StructType(_)
        | BasicTypeEnum::VectorType(_)
        | BasicTypeEnum::ScalableVectorType(_) => Err(IrError::shape(invariant)),
    }
}

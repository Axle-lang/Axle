//! Building and reading a function's shape: the parameter at an index, the
//! array type for a count, and the `FunctionType` an ABI row describes.
//!
//! The first two fail the same way — by answering with something plausible.
//! `get_nth_param` and `array_type` both take a `u32`, and the values a back
//! end holds are a `usize` index and a `u64` count. A narrowed count builds an
//! `[N x T]` shorter than the program allocated, and every address computed
//! through it lands inside that shorter one; a `None` parameter means the LLVM
//! signature and the list being walked disagree, and a caller that reads it as
//! "optional" drops what it was applying with no diagnostic. Both refuse here
//! instead, once, rather than at each call site.

use inkwell::types::{BasicMetadataTypeEnum, BasicType};

use axle_common::IntBits;

use crate::builder::sealed::Wraps;
use crate::builder::{
    ArrayRepr, FloatBits, FnParams, FnRepr, Function, IrError, IrResult, Packing, Repr, Types,
    Value,
};

/// The signature being walked has more parameters than the function declares.
const PARAM_INDEX_PAST_END: &str = "nth_param: the function has no parameter at that index";

/// The element count is past what LLVM's `u32` array length can carry.
const ARRAY_COUNT_PAST_U32: &str = "array_type_of: the element count exceeds LLVM's u32 bound";

/// Parameter `index` of `f`.
///
/// # Errors
/// [`IrError::Shape`](crate::ir::IrError::Shape) when `f` declares no parameter there — which means the
/// caller's parameter list and the LLVM signature disagree, not that the
/// parameter is optional.
pub fn nth_param<'ctx>(f: Function<'ctx>, index: usize) -> IrResult<Value<'ctx>> {
    u32::try_from(index)
        .ok()
        .and_then(|i| f.param(i))
        .ok_or_else(|| {
            IrError::shape_detail(
                PARAM_INDEX_PAST_END,
                format!(
                    "{} declares {} parameter(s), asked for index {index}",
                    f.llvm().get_name().to_string_lossy(),
                    f.llvm().count_params()
                ),
            )
        })
}

/// The `[count x elem]` type.
///
/// # Errors
/// [`IrError::Shape`](crate::ir::IrError::Shape) when `count` is past `u32::MAX`, naming it. Narrowing
/// instead would build a shorter array than the program asked for, and every
/// address computed through it would land inside that shorter one.
pub fn array_type_of<'ctx>(elem: impl Into<Repr<'ctx>>, count: u64) -> IrResult<ArrayRepr<'ctx>> {
    let n = u32::try_from(count)
        .map_err(|_| IrError::shape_detail(ARRAY_COUNT_PAST_U32, format!("count {count}")))?;
    Ok(ArrayRepr::wrap(elem.into().llvm().array_type(n)))
}

/// A parameter of a C-ABI signature the caller holds without LLVM in reach.
///
/// The kernel's own copy, for the reason [`crate::dispatch::Arity`] is one: a
/// back end's table states a signature in whatever vocabulary it has, and maps
/// onto this at the registration point. Reading the back end's enum instead
/// would put this crate on the domain table that declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbiParam {
    /// An opaque pointer.
    Ptr,
    /// A 32-bit integer.
    I32,
    /// A 64-bit integer.
    I64,
    /// A 64-bit float.
    F64,
}

/// What such a signature answers with. [`AbiParam`]'s companion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbiReturn {
    /// Nothing.
    Void,
    /// An opaque pointer.
    Ptr,
    /// A 32-bit integer.
    I32,
    /// A 64-bit integer.
    I64,
    /// An `i1` — what a polling primitive answers.
    Bool,
}

/// The LLVM signature an ABI row describes.
///
/// The one place a signature stated without LLVM becomes a `FunctionType`. It
/// lives here because a caller that assembled the parameter list itself would
/// import inkwell's type enums to do it, which is the dependency the back end
/// is being taken off.
pub fn abi_fn_type<'ctx>(types: Types<'ctx>, params: &[AbiParam], ret: AbiReturn) -> FnRepr<'ctx> {
    let mut declared = FnParams::with_capacity(params.len());
    for p in params {
        let declared_as: Repr<'ctx> = match p {
            AbiParam::Ptr => types.pointer().into(),
            AbiParam::I32 => types.int(IntBits::B32).into(),
            AbiParam::I64 => types.int(IntBits::B64).into(),
            AbiParam::F64 => types.float(FloatBits::B64).into(),
        };
        declared.push(declared_as);
    }
    match ret {
        AbiReturn::Void => declared.fn_type_void(types),
        AbiReturn::Ptr => declared.fn_type(types.pointer()),
        AbiReturn::I32 => declared.fn_type(types.int(IntBits::B32)),
        AbiReturn::I64 => declared.fn_type(types.int(IntBits::B64)),
        AbiReturn::Bool => declared.fn_type(types.bool()),
    }
}

/// What a runtime symbol with no `abi::runtime_fn` row answers.
///
/// The catalogue spells every return a row can hold, so what is left is the
/// two shapes it cannot: a symbol resolved by a name mangled at the site, and
/// the register pair a magic-division constant comes back in. Naming them is
/// what keeps the back end from building an LLVM type to say the same thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapedReturn {
    /// A pointer the callee produced — a fresh string object, a buffer.
    Handle,
    /// Two machine words in a register pair.
    WordPair,
}

/// The LLVM signature of an uncatalogued symbol: a return named rather than
/// built, over parameter types the caller holds.
///
/// Crate-private: [`CallArgs::shaped_fn_type`](crate::calls::CallArgs::shaped_fn_type)
/// is the door, and it derives the parameters from the arguments. Reaching this
/// directly is how the two lists came apart in the first place.
pub(crate) fn shaped_fn_type<'ctx>(
    types: Types<'ctx>,
    params: &[BasicMetadataTypeEnum<'ctx>],
    ret: ShapedReturn,
) -> FnRepr<'ctx> {
    let returns: Repr<'ctx> = match ret {
        ShapedReturn::Handle => types.pointer().into(),
        ShapedReturn::WordPair => {
            let word = types.int(IntBits::B64).into();
            types.struct_of(&[word, word], Packing::Padded).into()
        }
    };
    FnRepr::wrap(returns.llvm().fn_type(params, false))
}

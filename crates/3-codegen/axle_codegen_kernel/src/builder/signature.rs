//! Reading a function's own shape: the parameter at an index, and the array
//! type for a count.
//!
//! Two questions a back-end asks constantly, both of which fail the same way —
//! by answering with something plausible.
//!
//! # The parameter
//!
//! `FunctionValue::get_nth_param` takes a `u32` and answers `None` past the
//! end. A caller working from its own parameter list converts the index and
//! decides what a `None` means, and across a back-end those decisions diverge:
//! one site raises a typed error, another skips the parameter and carries on.
//! The second is the dangerous reading. A `None` means the LLVM signature and
//! the list being walked disagree about how many parameters there are — and a
//! pass that *skips* on disagreement drops whatever it was applying, silently.
//! An attribute not applied is an optimisation lost with no diagnostic; a
//! parameter not bound is worse.
//!
//! So the answer is one: a missing parameter is a refusal that names the
//! function and the index, and the index conversion happens here rather than
//! at every call site.
//!
//! # The count
//!
//! `Type::array_type` takes a `u32` too, and a back-end's element counts are
//! `u64`. Truncating one gives an `[N x T]` of the wrong length, which is not
//! an error anywhere downstream: it is a GEP that addresses inside a shorter
//! array than the program allocated. `array_type_of` refuses the count LLVM
//! cannot carry instead of narrowing it.

use inkwell::types::{ArrayType, BasicType};
use inkwell::values::{BasicValueEnum, FunctionValue};

use super::{IrError, IrResult};

/// The signature being walked has more parameters than the function declares.
const PARAM_INDEX_PAST_END: &str = "nth_param: the function has no parameter at that index";

/// The element count is past what LLVM's `u32` array length can carry.
const ARRAY_COUNT_PAST_U32: &str = "array_type_of: the element count exceeds LLVM's u32 bound";

/// Parameter `index` of `f`.
///
/// # Errors
/// [`IrError::Shape`] when `f` declares no parameter there — which means the
/// caller's parameter list and the LLVM signature disagree, not that the
/// parameter is optional.
pub fn nth_param<'ctx>(f: FunctionValue<'ctx>, index: usize) -> IrResult<BasicValueEnum<'ctx>> {
    u32::try_from(index)
        .ok()
        .and_then(|i| f.get_nth_param(i))
        .ok_or_else(|| {
            IrError::shape_detail(
                PARAM_INDEX_PAST_END,
                format!(
                    "{} declares {} parameter(s), asked for index {index}",
                    f.get_name().to_string_lossy(),
                    f.count_params()
                ),
            )
        })
}

/// The `[count x elem]` type.
///
/// # Errors
/// [`IrError::Shape`] when `count` is past `u32::MAX`, naming it. Narrowing
/// instead would build a shorter array than the program asked for, and every
/// address computed through it would land inside that shorter one.
pub fn array_type_of<'ctx, T: BasicType<'ctx>>(elem: T, count: u64) -> IrResult<ArrayType<'ctx>> {
    let n = u32::try_from(count)
        .map_err(|_| IrError::shape_detail(ARRAY_COUNT_PAST_U32, format!("count {count}")))?;
    Ok(elem.array_type(n))
}

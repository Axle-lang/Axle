//! Heap allocation: the call, the attributes, and the refusal check, as one
//! operation.
//!
//! An allocator answers null when the machine refuses, and every caller writes
//! through the pointer straight away — a header at `ptr - 8`, a fill loop, a
//! constructor. A check the caller has to remember is a check the next caller
//! forgets: the previous shape guarded one of the two heap-array emitters while
//! the other stored through the pointer with nothing between.
//!
//! So there is no unchecked pointer to obtain. [`emit_checked_alloc`] is the
//! only way to allocate, and it returns the pointer *after* branching on null.
//! It also attaches `align` and `dereferenceable_or_null`, so the call site
//! never escapes to a caller who could forget those either.
//!
//! Language-agnostic (L0, R-09): the allocator is whatever [`FunctionValue`]
//! the caller declared and the abort is a function plus its arguments — the
//! caller supplies `axle_panic_msg` and its message, the kernel the branch.

use inkwell::context::Context;
use inkwell::values::{FunctionValue, PointerValue};

use crate::attributes::{apply_call_return_align, apply_call_return_dereferenceable_or_null};
use crate::builder::CallArgs;
use crate::builder::{FnBuilder, IrError, IrResult};
use crate::downcast::expect_ptr;

/// One allocation request.
pub struct AllocRequest<'ctx, 'a> {
    /// The allocator to call.
    pub allocator: FunctionValue<'ctx>,
    /// Its arguments — a byte count, or a pointer and a byte count.
    pub args: &'a CallArgs<'ctx>,
    /// `align(n)` for the returned pointer.
    pub align: u32,
    /// `dereferenceable_or_null(n)` when the request size is a compile-time
    /// constant. `None` for a dynamic size, which states nothing.
    pub dereferenceable: Option<u64>,
}

/// What the panic block does when the allocator answers null.
///
/// A function and its arguments rather than a closure: the abort is one call
/// and an `unreachable`, and taking it as data keeps this module free of the
/// caller's error type.
pub struct NullAbort<'ctx, 'a> {
    /// The function the panic block calls.
    pub panic_fn: FunctionValue<'ctx>,
    /// Its arguments, typically one pointer to a message.
    pub args: &'a CallArgs<'ctx>,
}

/// The block and value labels the emitted shape carries.
pub struct AllocLabels<'a> {
    /// Names the call to the allocator.
    pub call: &'a str,
    /// Names the `icmp eq ptr … null`.
    pub is_null: &'a str,
    /// The block the null path branches to.
    pub panic_block: &'a str,
    /// The block execution continues in.
    pub ok_block: &'a str,
    /// Names the call inside the panic block.
    pub abort_call: &'a str,
}

/// Allocate, and hand back a pointer that is already known non-null.
///
/// The null path ends in `unreachable`, so the result is non-null on every
/// path a caller can observe and LLVM may propagate that into the stores that
/// follow. The builder is left positioned where execution continues.
///
/// # Errors
///
/// [`IrError::Shape`](crate::ir::IrError::Shape) when the allocator's call site yields no value or yields
/// something that is not a pointer — a signature the caller declared wrongly,
/// surfaced here rather than at `module.verify()`.
pub fn emit_checked_alloc<'ctx>(
    ir: &FnBuilder<'ctx, '_>,
    context: &'ctx Context,
    req: AllocRequest<'ctx, '_>,
    labels: AllocLabels<'_>,
    on_null: NullAbort<'ctx, '_>,
) -> IrResult<PointerValue<'ctx>> {
    let site = ir.call(req.allocator, req.args, labels.call)?;
    apply_call_return_align(context, site, req.align);
    if let Some(bytes) = req.dereferenceable {
        apply_call_return_dereferenceable_or_null(context, site, bytes);
    }

    let returned = site
        .try_as_basic_value()
        .basic()
        .ok_or_else(|| IrError::shape("allocator call returned no value"))?;
    let ptr = expect_ptr(returned, "an allocator returns a pointer")
        .map_err(|_| IrError::shape("allocator call did not return a pointer"))?;

    let function = ir.current_function()?;
    let panic_bb = ir.append_in(function, labels.panic_block);
    let ok_bb = ir.append_in(function, labels.ok_block);
    let is_null = ir.is_null(ptr, labels.is_null)?;
    ir.cond_br(is_null, panic_bb, ok_bb)?;

    ir.position(panic_bb);
    ir.call(on_null.panic_fn, on_null.args, labels.abort_call)?;
    ir.unreachable()?;

    ir.position(ok_bb);
    Ok(ptr)
}

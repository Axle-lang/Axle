//! Heap allocation: the call, the attributes, and the refusal check, as one
//! operation.
//!
//! An allocator answers null when the machine refuses, and every caller writes
//! through the pointer straight away — a header at `ptr - 8`, a fill loop, a
//! constructor. A check the caller has to remember is a check the next caller
//! forgets: with two heap-array emitters, one guarded and the other storing
//! through the pointer with nothing between, the unguarded one is the bug.
//!
//! So there is no unchecked pointer to obtain. [`emit_checked_alloc`] is the
//! only way to allocate, and it returns the pointer *after* branching on null.
//! It also attaches `align` and `dereferenceable_or_null`, so the call site
//! never escapes to a caller who could forget those either.
//!
//! Language-agnostic (L0, R-09): the allocator is whatever [`Function`]
//! the caller declared and the abort is a function plus its arguments — the
//! caller supplies the panic function and its message, the kernel the branch.

use crate::annotate::attributes::{
    apply_call_return_align, apply_call_return_dereferenceable_or_null, ProvenAlignment,
};
use crate::builder::{
    CallArgs, FnBuilder, Function, GuardAbort, IrError, IrResult, Pointer, SplitLabels,
};
use crate::downcast::{call_site_basic, expect_ptr};

/// One allocation request.
pub struct AllocRequest<'ctx, 'a> {
    /// The allocator to call.
    pub allocator: Function<'ctx>,
    /// Its arguments — a byte count, or a pointer and a byte count.
    pub args: &'a CallArgs<'ctx>,
    /// `align(n)` for the returned pointer, in bytes — the proof one may state
    /// about an allocator's return, already narrowed to
    /// [`MAX_CLAIMABLE_ALIGN`](crate::annotate::MAX_CLAIMABLE_ALIGN).
    pub align: ProvenAlignment,
    /// `dereferenceable_or_null(n)` when the request size is a compile-time
    /// constant. `None` for a dynamic size, which states nothing.
    pub dereferenceable: Option<u64>,
}

/// The block and value labels the emitted shape carries.
pub struct AllocLabels<'a> {
    /// Names the call to the allocator.
    pub call: &'a str,
    /// Names the `icmp eq ptr … null`.
    pub compare: &'a str,
    /// The two blocks, composed for `GuardLabels`'s reason: this is the same
    /// split skeleton, over a null check rather than a range one.
    pub split: SplitLabels<'a>,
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
/// [`IrError::Shape`](crate::ir::IrError::Shape) when the allocator's call site
/// yields no value or yields something that is not a pointer — a signature the
/// caller declared wrongly, surfaced here rather than at `module.verify()`.
pub fn emit_checked_alloc<'ctx>(
    ir: &FnBuilder<'ctx, '_>,
    req: AllocRequest<'ctx, '_>,
    labels: AllocLabels<'_>,
    on_null: GuardAbort<'ctx, '_>,
) -> IrResult<Pointer<'ctx>> {
    let context = ir.types().context();
    let site = ir.call(req.allocator, req.args, labels.call)?;
    apply_call_return_align(context, site, req.align);
    if let Some(bytes) = req.dereferenceable {
        apply_call_return_dereferenceable_or_null(context, site, bytes);
    }

    let returned =
        call_site_basic(site).ok_or_else(|| IrError::shape("allocator call returned no value"))?;
    let ptr = expect_ptr(returned, "an allocator returns a pointer")?;

    // The same skeleton a bounds guard emits, through the same door: two
    // blocks, the branch, the call, the `unreachable`, and the constant fold a
    // second copy would not have. What it does not mint is a proof — an
    // `InBounds` is about an index, and a null check bounds nothing.
    let split = ir.guard_split(ir.is_null(ptr, labels.compare)?, &labels.split)?;
    if let Some(split) = split {
        ir.call(on_null.panic_fn, on_null.args, labels.abort_call)?;
        ir.unreachable()?;
        ir.resume_after_guard(split);
    }
    Ok(ptr)
}

//! Attributes attached to a direct **call site**, as opposed to a callee
//! declaration.
//!
//! A declaration states what a function always does; a call site states what
//! *this* call knows. An allocator's result carries the caller's element
//! alignment and its byte count — facts the callee never had — and the inline
//! memcpy / memset lowerings widen their operands the same way.
//!
//! Split from the declaration attributes beside them because the two take a
//! different LLVM value and answer a different question, and together they were
//! over the file cap.

use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;

use super::align::ProvenAlignment;
use super::kind::valued_attr;
use super::labels::{LL_ALIGN, LL_DEREFERENCEABLE_OR_NULL};
use crate::builder::sealed::Wraps;
use crate::builder::{CallSite, Types};

/// Attach `align(n)` to the **return** of a direct call site — an allocator's
/// result, where the alignment is the caller's element alignment rather than
/// anything the callee declared.
///
/// Takes a [`ProvenAlignment`], which only exists for a representable operand
/// already capped at the claimable ceiling, so this door cannot print the
/// `align(0)` / `align(12)` LLVM rejects at `verify()`.
pub(crate) fn apply_call_return_align<'ctx>(
    context: &'ctx Context,
    site: CallSite<'ctx>,
    alignment: ProvenAlignment,
) {
    site.llvm().add_attribute(
        AttributeLoc::Return,
        valued_attr(context, LL_ALIGN, u64::from(alignment.bytes())),
    );
}

/// Attach `dereferenceable_or_null(n)` to the **return** of a direct call site:
/// the libc contract, where the result addresses `n` live bytes or is null.
///
/// The `_or_null` form and not [`apply_return_dereferenceable`]: an allocator
/// may refuse, and claiming the plain form would let a speculated load through
/// on the refusal path.
pub(crate) fn apply_call_return_dereferenceable_or_null<'ctx>(
    context: &'ctx Context,
    site: CallSite<'ctx>,
    n: u64,
) {
    site.llvm().add_attribute(
        AttributeLoc::Return,
        valued_attr(context, LL_DEREFERENCEABLE_OR_NULL, n),
    );
}

/// Attach `align(n)` to parameter `param_idx` of a direct call site, used by
/// the inline memcpy / memset lowerings to widen the emitted load+store to a
/// vector.
///
/// The only call-site parameter attribute with a caller, and that follows from
/// where the facts live. Sema stamps its nullness and aliasing verdicts on the
/// **parameter**, which `functions::declare` reads onto the declaration, and
/// nothing proves a fact about one call that the declaration cannot state for
/// every call. An alignment is the exception: it is a property of the pointer
/// this call was handed, not of the parameter every caller fills.
///
/// Takes a [`ProvenAlignment`] — the same proof the declaration door takes — so
/// the operand is representable and capped by construction. The caller owes the
/// proof's soundness, not its shape.
pub fn apply_call_param_align<'ctx>(
    types: Types<'ctx>,
    site: CallSite<'ctx>,
    alignment: ProvenAlignment,
    param_idx: u32,
) {
    site.llvm().add_attribute(
        AttributeLoc::Param(param_idx),
        valued_attr(types.context(), LL_ALIGN, u64::from(alignment.bytes())),
    );
}

/// Set the LLVM calling convention on a direct *call site* — the mirror of
/// [`set_call_conv`](crate::annotate::set_call_conv) that keeps a call convention matched to its callee's
/// declaration (a mismatch is undefined behaviour).
pub fn set_call_site_conv(site: CallSite<'_>, conv: u32) {
    site.llvm().set_call_convention(conv);
}

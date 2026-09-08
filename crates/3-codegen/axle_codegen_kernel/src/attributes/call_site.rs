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

use super::{
    enum_attr, require_representable_align, valued_attr, AttrKind, SPELL_ALIGN,
    SPELL_DEREFERENCEABLE_OR_NULL,
};
use crate::builder::IrResult;
use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::values::CallSiteValue;

/// Attach `align(n)` to the **return** of a direct call site — an allocator's
/// result, where the alignment is the caller's element alignment rather than
/// anything the callee declared.
pub fn apply_call_return_align<'ctx>(context: &'ctx Context, site: CallSiteValue<'ctx>, n: u32) {
    site.add_attribute(
        AttributeLoc::Return,
        valued_attr(context, SPELL_ALIGN, u64::from(n)),
    );
}

/// Attach `dereferenceable_or_null(n)` to the **return** of a direct call site:
/// the libc contract, where the result addresses `n` live bytes or is null.
///
/// The `_or_null` form and not [`apply_return_dereferenceable`]: an allocator
/// may refuse, and claiming the plain form would let a speculated load through
/// on the refusal path.
pub fn apply_call_return_dereferenceable_or_null<'ctx>(
    context: &'ctx Context,
    site: CallSiteValue<'ctx>,
    n: u64,
) {
    site.add_attribute(
        AttributeLoc::Return,
        valued_attr(context, SPELL_DEREFERENCEABLE_OR_NULL, n),
    );
}

/// Attach a zero-payload enum attribute to parameter `param_idx` of a
/// direct *call site* (as opposed to the callee declaration). The
/// `@llvm.memcpy.inline` / `@llvm.memset.inline` lowerings stamp `align`
/// on their pointer operands this way — use [`apply_call_param_valued`]
/// for the integer-valued forms.
///
/// The zero-payload form has no back-end caller, and that follows from where
/// the facts live: a call-site attribute states something about *this* call
/// that the declaration cannot state for every call, and sema stamps its
/// nullness / aliasing verdicts on the **parameter**, which
/// `functions::declare` reads onto the declaration. Nothing yet proves a
/// per-call fact, so nothing yet has one to attach. It is exported as the
/// call-site peer of [`apply_param_attr`](super::apply_param_attr), the way
/// [`apply_call_param_valued`] and [`apply_call_param_align`] are.
pub fn apply_call_param_attr<'ctx>(
    context: &'ctx Context,
    site: CallSiteValue<'ctx>,
    kind: AttrKind,
    param_idx: u32,
) {
    site.add_attribute(AttributeLoc::Param(param_idx), enum_attr(context, kind));
}

/// Attach `align(n)` to parameter `param_idx` of a direct call site — the
/// call-site mirror of [`apply_param_align`], used by the inline
/// memcpy / memset lowerings to widen the emitted load+store to a vector.
///
/// # Errors
/// [`IrError::Shape`] when `n` is not a non-zero power of two within LLVM's
/// range (see [`apply_param_align`]).
pub fn apply_call_param_align<'ctx>(
    context: &'ctx Context,
    site: CallSiteValue<'ctx>,
    n: u64,
    param_idx: u32,
) -> IrResult<()> {
    require_representable_align(n)?;
    site.add_attribute(
        AttributeLoc::Param(param_idx),
        valued_attr(context, SPELL_ALIGN, n),
    );
    Ok(())
}

/// Set the LLVM calling convention on a direct *call site* — the mirror of
/// [`set_call_conv`] that keeps a call convention matched to its callee's
/// declaration (a mismatch is undefined behaviour).
pub fn set_call_site_conv(site: CallSiteValue<'_>, conv: u32) {
    site.set_call_convention(conv);
}

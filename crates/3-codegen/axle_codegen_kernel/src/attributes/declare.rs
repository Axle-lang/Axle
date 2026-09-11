//! Attaching one attribute to a declaration: function, parameter or return
//! slot, plus the calling-convention setter.
//!
//! Entry: an inkwell `FunctionValue` plus a typed [`AttrKind`] (or a numeric
//! operand for the integer-valued forms). Exit: the attribute installed at the
//! requested position. Which attribute a function earns is the back end\'s,
//! read off the HIR; this only attaches the one it is told to.

use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::values::FunctionValue;

use super::align::require_representable_align;
use super::effects::MemoryEffectSpec;
use super::kind::{
    enum_attr, valued_attr, AttrKind, SPELL_ALIGN, SPELL_ALLOCSIZE, SPELL_DEREFERENCEABLE,
    SPELL_MEMORY,
};
use crate::builder::IrResult;

/// Attach a zero-payload enum attribute (`nounwind`, `cold`, …) to the
/// function itself.
pub(crate) fn apply_fn_attr<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    kind: AttrKind,
) {
    llvm_fn.add_attribute(AttributeLoc::Function, enum_attr(context, kind));
}

/// Attach `allocsize(elt_size_arg [, num_elts_arg])` to `llvm_fn`.
///
/// LLVM packs the two argument indices into the attribute's `u64` value —
/// `(elt_size << 32) | num_elts`, with `num_elts = 0xFFFFFFFF` meaning
/// "no count argument" (single-arg `allocsize(elt_size)`, the `malloc`
/// shape). The two-argument form is for `calloc`-like allocators.
pub(crate) fn apply_fn_allocsize<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    elt_size_arg: u32,
    num_elts_arg: Option<u32>,
) {
    let num_elts = num_elts_arg.unwrap_or(u32::MAX) as u64;
    let value = ((elt_size_arg as u64) << 32) | num_elts;
    llvm_fn.add_attribute(
        AttributeLoc::Function,
        valued_attr(context, SPELL_ALLOCSIZE, value),
    );
}

/// Attach the typed `memory(…)` attribute to `llvm_fn` from a packed
/// [`MemoryEffectSpec`]. The caller owns the decision to attach at all:
/// an effect that equals LLVM's implicit default (full read-write) is
/// better expressed by *not* calling this than by attaching a redundant
/// attribute.
pub(crate) fn apply_fn_memory_effect<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    effect: MemoryEffectSpec,
) {
    llvm_fn.add_attribute(
        AttributeLoc::Function,
        valued_attr(context, SPELL_MEMORY, effect.pack()),
    );
}

/// Attach a string key/value attribute (`"frame-pointer"="all"`, …) to
/// the function. String attributes are not gated by a kind-id table, so
/// this always succeeds.
pub(crate) fn apply_fn_string<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    key: &str,
    value: &str,
) {
    let attr = context.create_string_attribute(key, value);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

/// Attach a zero-payload enum attribute (`nonnull`, `noalias`, `readonly`,
/// `captures`, …) to parameter `param_idx` of `llvm_fn`.
pub(crate) fn apply_param_attr<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    kind: AttrKind,
    param_idx: u32,
) {
    llvm_fn.add_attribute(AttributeLoc::Param(param_idx), enum_attr(context, kind));
}

/// Attach `dereferenceable(n)` to parameter `param_idx` — the pointer
/// addresses at least `n` bytes of a live allocation, letting LLVM
/// speculate / hoist loads through it. The caller guarantees `n` is a
/// sound lower bound (an over-stated `n` is UB on a speculative load).
pub(crate) fn apply_param_dereferenceable<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    n: u64,
    param_idx: u32,
) {
    llvm_fn.add_attribute(
        AttributeLoc::Param(param_idx),
        valued_attr(context, SPELL_DEREFERENCEABLE, n),
    );
}

/// Attach `align(n)` to parameter `param_idx` — the pointer is known to be
/// `n`-byte aligned, letting LLVM emit aligned / vectorised accesses. The
/// caller guarantees `n` is a true lower bound (an over-stated alignment
/// is UB on the first misaligned access).
///
/// # Errors
/// [`IrError::Shape`](crate::ir::IrError::Shape) when `n` is not a non-zero power of two within LLVM's
/// range — a value LLVM would reject at `verify()`, long after this site.
pub(crate) fn apply_param_align<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    n: u64,
    param_idx: u32,
) -> IrResult<()> {
    require_representable_align(n)?;
    llvm_fn.add_attribute(
        AttributeLoc::Param(param_idx),
        valued_attr(context, SPELL_ALIGN, n),
    );
    Ok(())
}

/// Attach a zero-payload enum attribute (`noalias`, `nonnull`, `noundef`)
/// to the return position of `llvm_fn`.
pub(crate) fn apply_return_attr<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    kind: AttrKind,
) {
    llvm_fn.add_attribute(AttributeLoc::Return, enum_attr(context, kind));
}

/// Attach `dereferenceable(n)` to the **return** position — the return
/// mirror of [`apply_param_dereferenceable`], for an allocator whose
/// returned pointer addresses a known minimum of live bytes. Same
/// obligation: `n` is a sound lower bound, and overstating it is UB on a
/// speculated load.
pub(crate) fn apply_return_dereferenceable<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    n: u64,
) {
    llvm_fn.add_attribute(
        AttributeLoc::Return,
        valued_attr(context, SPELL_DEREFERENCEABLE, n),
    );
}

/// Set the LLVM calling convention on a function *definition*. `conv` is
/// the numeric convention id (e.g. `fastcc`); the back-end owns the choice
/// and the decl↔call-site symmetry it must preserve.
pub(crate) fn set_call_conv(llvm_fn: FunctionValue<'_>, conv: u32) {
    llvm_fn.set_call_conventions(conv);
}

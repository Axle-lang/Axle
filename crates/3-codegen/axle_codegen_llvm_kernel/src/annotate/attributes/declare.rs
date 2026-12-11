//! Attaching one attribute to a declaration: function, parameter or return
//! slot, plus the calling-convention setter.
//!
//! Entry: a [`Function`] plus a typed [`AttrKind`] (or a numeric operand for
//! the integer-valued forms). Exit: the attribute installed at the requested
//! position. Which attribute a function earns is the back end's, read off its own
//! program; this only attaches the one it is told to.

use inkwell::attributes::AttributeLoc;

use super::align::ProvenAlignment;
use super::alloc_kind::AllocFnKind;
use super::effects::MemoryEffectSpec;
use super::kind::{enum_attr, enum_kind_id, valued_attr, AttrKind};
use super::labels::{LL_ALIGN, LL_ALLOCKIND, LL_ALLOCSIZE, LL_DEREFERENCEABLE, LL_MEMORY};
use super::value_range::ValueRange;
use crate::builder::sealed::Wraps;
use crate::builder::{Function, Types};

/// Attach a zero-payload enum attribute (`nounwind`, `cold`, …) to the
/// function itself.
pub(crate) fn apply_fn_attr<'ctx>(types: Types<'ctx>, function: Function<'ctx>, kind: AttrKind) {
    function
        .llvm()
        .add_attribute(AttributeLoc::Function, enum_attr(types.context(), kind));
}

/// Remove a zero-payload enum attribute (`noreturn`, `cold`, …) from the
/// function itself, if it carries one.
///
/// The inverse of [`apply_fn_attr`], for the finished-module pass that
/// enforces an invariant an earlier stage (a derivation or LLVM's own
/// inference) may have broken. Idempotent: removing an attribute the
/// function does not carry is a no-op.
pub fn remove_fn_attr(function: Function<'_>, kind: AttrKind) {
    function
        .llvm()
        .remove_enum_attribute(AttributeLoc::Function, enum_kind_id(kind));
}

/// Attach `allocsize(elt_size_arg [, num_elts_arg])` to `function`.
///
/// LLVM packs the two argument indices into the attribute's `u64` value —
/// `(elt_size << 32) | num_elts`, with `num_elts = 0xFFFFFFFF` meaning
/// "no count argument" (single-arg `allocsize(elt_size)`, the `malloc`
/// shape). The two-argument form is for `calloc`-like allocators.
pub(crate) fn apply_fn_allocsize<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    elt_size_arg: u32,
    num_elts_arg: Option<u32>,
) {
    let num_elts = num_elts_arg.unwrap_or(u32::MAX) as u64;
    let value = ((elt_size_arg as u64) << 32) | num_elts;
    function.llvm().add_attribute(
        AttributeLoc::Function,
        valued_attr(types.context(), LL_ALLOCSIZE, value),
    );
}

/// Attach `allockind(...)` to `function`: the role it plays in LLVM's
/// allocator model. The enum form is the only one LLVM consults.
pub(crate) fn apply_fn_alloc_kind<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    kind: AllocFnKind,
) {
    function.llvm().add_attribute(
        AttributeLoc::Function,
        valued_attr(types.context(), LL_ALLOCKIND, kind.bits()),
    );
}

/// Attach the typed `memory(…)` attribute to `function` from a packed
/// [`MemoryEffectSpec`]. The caller owns the decision to attach at all:
/// an effect that equals LLVM's implicit default (full read-write) is
/// better expressed by *not* calling this than by attaching a redundant
/// attribute.
pub(crate) fn apply_fn_memory_effect<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    effect: MemoryEffectSpec,
) {
    function.llvm().add_attribute(
        AttributeLoc::Function,
        valued_attr(types.context(), LL_MEMORY, effect.pack()),
    );
}

/// Attach a string key/value attribute (`"frame-pointer"="all"`, …) to
/// the function. String attributes are not gated by a kind-id table, so
/// this always succeeds.
pub(crate) fn apply_fn_string<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    key: &str,
    value: &str,
) {
    let attr = types.context().create_string_attribute(key, value);
    function.llvm().add_attribute(AttributeLoc::Function, attr);
}

/// Attach a zero-payload enum attribute (`nonnull`, `noalias`, `readonly`,
/// `captures`, …) to parameter `param_idx` of `function`.
pub(crate) fn apply_param_attr<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    kind: AttrKind,
    param_idx: u32,
) {
    function.llvm().add_attribute(
        AttributeLoc::Param(param_idx),
        enum_attr(types.context(), kind),
    );
}

/// Attach `dereferenceable(n)` to parameter `param_idx` — the pointer
/// addresses at least `n` bytes of a live allocation, letting LLVM
/// speculate / hoist loads through it. The caller guarantees `n` is a
/// sound lower bound (an over-stated `n` is UB on a speculative load).
pub(crate) fn apply_param_dereferenceable<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    n: u64,
    param_idx: u32,
) {
    function.llvm().add_attribute(
        AttributeLoc::Param(param_idx),
        valued_attr(types.context(), LL_DEREFERENCEABLE, n),
    );
}

/// Attach `align(n)` to parameter `param_idx` — the pointer is known to be
/// `n`-byte aligned, letting LLVM emit aligned / vectorised accesses.
///
/// Takes a [`ProvenAlignment`], which only exists for a representable operand
/// already capped at the claimable ceiling, so this door cannot print the
/// `align(0)` / `align(12)` LLVM rejects at `verify()`. The caller still owes
/// the proof's soundness: an over-stated alignment is undefined behaviour on
/// the first misaligned access.
pub(crate) fn apply_param_align<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    alignment: ProvenAlignment,
    param_idx: u32,
) {
    function.llvm().add_attribute(
        AttributeLoc::Param(param_idx),
        valued_attr(types.context(), LL_ALIGN, u64::from(alignment.bytes())),
    );
}

/// Attach `range(iN lo, hi)` to parameter `param_idx` — every value the caller
/// passes lies in `range`, and a value outside it is `poison`. The caller owes the
/// promise's soundness, and that `param_idx` is an integer of `range`'s width,
/// which `apply_fn_plan` screens before this runs.
pub(crate) fn apply_param_range<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    range: ValueRange,
    param_idx: u32,
) {
    function.llvm().add_attribute(
        AttributeLoc::Param(param_idx),
        range.attribute(types.context()),
    );
}

/// Attach `range(iN lo, hi)` to the **return** position — the return mirror of
/// [`apply_param_range`]: every value the function returns lies in `range`.
pub(crate) fn apply_return_range<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    range: ValueRange,
) {
    function
        .llvm()
        .add_attribute(AttributeLoc::Return, range.attribute(types.context()));
}

/// Attach a zero-payload enum attribute (`noalias`, `nonnull`, `noundef`)
/// to the return position of `function`.
pub(crate) fn apply_return_attr<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    kind: AttrKind,
) {
    function
        .llvm()
        .add_attribute(AttributeLoc::Return, enum_attr(types.context(), kind));
}

/// Attach `align(n)` to the **return** position — the return mirror of
/// [`apply_param_align`]. The caller owes the proof's soundness.
pub(crate) fn apply_return_align<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    alignment: ProvenAlignment,
) {
    function.llvm().add_attribute(
        AttributeLoc::Return,
        valued_attr(types.context(), LL_ALIGN, u64::from(alignment.bytes())),
    );
}

/// Attach `dereferenceable(n)` to the **return** position — the return
/// mirror of [`apply_param_dereferenceable`], for an allocator whose
/// returned pointer addresses a known minimum of live bytes. Same
/// obligation: `n` is a sound lower bound, and overstating it is UB on a
/// speculated load.
pub(crate) fn apply_return_dereferenceable<'ctx>(
    types: Types<'ctx>,
    function: Function<'ctx>,
    n: u64,
) {
    function.llvm().add_attribute(
        AttributeLoc::Return,
        valued_attr(types.context(), LL_DEREFERENCEABLE, n),
    );
}

/// Set the LLVM calling convention on a function *definition*. `conv` is
/// the numeric convention id (e.g. `fastcc`); the back-end owns the choice
/// and the decl↔call-site symmetry it must preserve.
pub(crate) fn set_call_conv(function: Function<'_>, conv: u32) {
    function.llvm().set_call_conventions(conv);
}

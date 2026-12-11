//! Function-level and parameter-level LLVM attribute derivers.
//!
//! These modules answer "which `nounwind` / `cold` / `noalias` /
//! `inlinehint` / runtime-helper attribute set does this function /
//! parameter deserve?" — never modify IR control flow.
//!
//! Three of them are not derivers but the vocabulary the derivers consume, and
//! they live here rather than beside the carrier that threads them: the
//! mechanism of stamping an attribute is the L0 kernel's
//! ([`axle_codegen_llvm_kernel::annotate`]), behind one door — a derivation files
//! into an [`annotate::FnAttrPlan`] and [`annotate::apply_fn_plan`] attaches it.
//! What the kernel may not spell, because it names no Axle type, is the thin
//! glue on this side:
//!
//! - [`memory_effect`] — maps Axle's `MemoryEffect` onto the kernel's
//!   position-independent [`annotate::MemoryEffectSpec`], and owns the policy of
//!   skipping the attach when the effect is LLVM's implicit default.
//! - [`names`] — the allocator `alloc-family` string-attribute key, whose values
//!   are the Axle-specific allocator partitions the layer-agnostic kernel cannot
//!   name.
//! - [`value_window`] — the `range` a bounded integer parameter or result earns,
//!   from sema's stamp and the build's linkage.

pub(crate) mod call_conv;
pub(crate) mod inline_hint;
pub(crate) mod memory_effect;
pub(crate) mod names;
pub(crate) mod param_attrs;
pub(crate) mod pointee;
pub(crate) mod return_attrs;
pub mod runtime_attrs;
pub(crate) mod value_window;

/// The attributes whose condition holds, from a table of
/// `(condition, attribute)` rows.
///
/// A table rather than a chain of `if`s: a condition added to the source is a
/// row added to the table, so the two stay the same length by construction.
pub(crate) fn holding<T>(rows: impl IntoIterator<Item = (bool, T)>) -> impl Iterator<Item = T> {
    rows.into_iter()
        .filter_map(|(holds, attr)| holds.then_some(attr))
}

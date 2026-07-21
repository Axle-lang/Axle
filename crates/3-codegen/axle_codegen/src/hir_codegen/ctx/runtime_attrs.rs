//! Thin shim that forwards to the keyed catalogue in
//! [`crate::hir_codegen::optimization::runtime_attrs`]. New attributes
//! belong in the catalogue.

use crate::hir_codegen::optimization::runtime_attrs;
use inkwell::context::Context;

/// Apply LLVM function attributes to runtime externs whose
/// observable effects are narrower than "may read and write
/// arbitrary memory and unwind". This covers the polling-model
/// exception-state readers + a couple of helpers that the codegen
/// calls in the hot post-call path.
///
/// The attribute set is attached at first declaration only;
/// `declare_runtime_fn` short-circuits on subsequent lookups and
/// returns the already-attributed function. Symbols not in the
/// catalogue keep the LLVM default (pessimistic, conservative).
///
/// The full per-symbol set comes from the catalogue: `nounwind`
/// (fold calls across throwing user-fn calls in the same basic block,
/// elide unwind-table entries), the typed `memory(...)` summary
/// (`memory(read)` on the exception-state / string readers,
/// `memory(inaccessiblemem: read)` on `axle_arena_mark`), and the
/// allocator-shaping columns (`allocsize` / `allockind` /
/// `alloc-family` / return-`noalias` / `nofree` / `willreturn`) on the
/// malloc-shaped rows. The `memory(...)` attribute is emitted through
/// the kernel's typed `apply_fn_memory_effect` builder (LLVM's
/// structured replacement for the pre-16 single-bit `readonly` fn
/// enum), not the legacy enum.
pub(super) fn apply_runtime_purity_attrs<'ctx>(
    ctx: &'ctx Context,
    symbol: &str,
    fn_val: inkwell::values::FunctionValue<'ctx>,
) {
    runtime_attrs::apply(ctx, symbol, fn_val);
}

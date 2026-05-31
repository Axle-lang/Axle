//! Thin shim that forwards to the keyed catalogue in
//! [`crate::hir_codegen::optimization::runtime_attrs`]. New attributes
//! belong in the catalogue.

use crate::hir_codegen::optimization::runtime_attrs;
use inkwell::context::Context;

/// Apply LLVM function attributes to runtime externs whose
/// observable effects are narrower than "may read and write
/// arbitrary memory and unwind". Today this covers the
/// polling-model exception-state readers + a couple of helpers
/// that the codegen calls in the hot post-call path.
///
/// The attribute is attached at first declaration only;
/// `declare_runtime_fn` short-circuits on subsequent lookups and
/// returns the already-attributed function. Symbols not in the
/// purity set keep the LLVM default (pessimistic, conservative).
///
/// LLVM 18 replaced the single-bit `readonly` function attribute
/// with the richer `memory(read)`, which inkwell 0.9 doesn't expose
/// via a typed builder. We therefore only apply `nounwind` here —
/// it lets LLVM fold the calls across throwing user-fn calls in
/// the same basic block and avoid emitting unwind-table entries
/// for them. CSE / LICM gains from `memory(read)` will land when
/// the bumped inkwell exposes the attribute (or via raw
/// `LLVMAddAttributeAtIndex` / `llvm-sys` if we go direct).
pub(super) fn apply_runtime_purity_attrs<'ctx>(
    ctx: &'ctx Context,
    symbol: &str,
    fn_val: inkwell::values::FunctionValue<'ctx>,
) {
    runtime_attrs::apply(ctx, symbol, fn_val);
}

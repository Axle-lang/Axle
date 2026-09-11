//! Facts stamped on a `HirFunction`, and the ABI shape they imply.
//!
//! Read by the pass-2 signature declaration, by the pass-3 parameter binding,
//! and by the call-site lowerers that need to know what the callee promises.

use axle_hir::analysis::{PurityInfo, TerminationInfo};
use axle_hir::{FunctionId, HirFunction, HirParameter, IntrinsicLowering, SelfAbiKind};

use crate::hir_codegen::ProgramCodegen;

/// How the `self` receiver crosses the ABI boundary.
///
/// Declared by the sema pass that gives the function its receiver — the one
/// that synthesises a native handle-class constructor knows by construction
/// that its FFI shim allocates the handle rather than receiving one. Codegen
/// matches the answer; it never asks what the function is *called*.
pub(in crate::hir_codegen) fn self_abi(f: &HirFunction) -> SelfAbiKind {
    f.self_abi
}

/// The HIR parameters the LLVM signature actually carries.
///
/// [`SelfAbiKind::SynthesizedNotPassed`] is the one shape where the HIR holds a
/// parameter the signature does not: sema keeps the synthetic `self` so
/// `new C(args)` validates under the standard `skip(1)` arity rule, while the
/// native shim `__axle_stdlib_<module>_<C>_new(args)` allocates the handle and
/// returns it. Every other shape passes its parameters through unchanged.
///
/// This is the single answer both the declaration ([`crate::hir_codegen::functions::declare`])
/// and the body's parameter binding ([`crate::hir_codegen::functions::bind_params`])
/// read, so the LLVM slot a parameter binds to is derived from the same fact
/// that decided whether the slot exists.
///
/// A stamp claiming a stripped receiver on a parameterless function yields an
/// empty slice rather than an out-of-range slice: the arity mismatch surfaces
/// downstream as a typed error, never as an index panic.
pub(in crate::hir_codegen) fn abi_params(f: &HirFunction) -> &[HirParameter] {
    f.params
        .get(self_abi(f).stripped_leading_params()..)
        .unwrap_or(&[])
}

/// Whether a call to `id` must be followed by the exception poll.
///
/// Conservative direction: sema marks every native / unresolved function as
/// may-throw, so an unknown callee keeps its poll. Claiming a callee cannot
/// throw drops the poll and lets a stashed exception escape its `try`.
pub(in crate::hir_codegen) fn may_throw(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> bool {
    cg.hir.may_throw_for(id)
}

/// Whether the function's body exits via `throw` on every path, so LLVM should
/// sink it out of line and weight the branches reaching it as unlikely.
pub(in crate::hir_codegen) fn is_cold(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> bool {
    cg.hir.cold_functions.contains(&id)
}

/// Whether the function's address is taken anywhere in the program. Gates the
/// `fastcc` calling convention, which is only sound when every call site is a
/// direct call the declaration and the site agree on.
pub(in crate::hir_codegen) fn address_taken(cg: &ProgramCodegen<'_, '_>, id: FunctionId) -> bool {
    cg.hir.address_taken.contains(&id)
}

/// Borrow the definition of `id`, or `None` for an id the program does not
/// carry (a fuzz / hand-built-HIR fixture can ship one).
pub(in crate::hir_codegen) fn definition<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir HirFunction> {
    cg.hir.try_function(id)
}

/// The LLVM intrinsic a faithful libm binding lowers to, stamped by sema's
/// `intrinsic_lowering`. `None` means "emit an ordinary call" — codegen never
/// inspects the linked symbol's name to decide.
pub(in crate::hir_codegen) fn intrinsic(
    cg: &ProgramCodegen<'_, '_>,
    id: FunctionId,
) -> Option<IntrinsicLowering> {
    definition(cg, id).and_then(|f| f.intrinsic)
}

/// The purity summary (`nofree` / `nosync` / the typed `memory(...)` effect),
/// or `None` when the analysis has no entry — which leaves the function with
/// LLVM's default of full read/write, the conservative shape.
pub(in crate::hir_codegen) fn purity<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir PurityInfo> {
    cg.hir.purity.get(&id)
}

/// The termination summary driving `willreturn` / `mustprogress`, or `None`
/// when the analysis has no entry — which leaves both attributes off.
pub(in crate::hir_codegen) fn termination<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: FunctionId,
) -> Option<&'hir TerminationInfo> {
    cg.hir.termination.get(&id)
}

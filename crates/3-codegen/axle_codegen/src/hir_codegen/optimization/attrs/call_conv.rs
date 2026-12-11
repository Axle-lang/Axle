//! LLVM calling-convention policy — `fastcc` where sema's
//! `HirFunction::call_convention` is [`CallConvention::Fast`], on a body of
//! internal linkage.
//!
//! Entry: the callee's [`HirFunction`], plus the `CallSite` for a direct
//! call. Exit: the declaration's convention as a plan value
//! ([`decl_conv`]), or `fastcc` stamped on the call site when eligible, the
//! default `ccc` left untouched otherwise.
//!
//! **Symmetry is the point.** A convention mismatch between a definition and
//! any call site is undefined behaviour, so `fastcc` reaches the declaration
//! ([`decl_conv`]) and every direct call site ([`apply_to_call_site`]) through
//! the one predicate [`is_fastcc_eligible`].
//!
//! Eligibility is sema's `HirFunction::call_convention`
//! (`hir_analyses::abi::call_convention`): only a free function that no native
//! symbol, `extern "C"` export, entry point or taken address exposes to a
//! caller outside the `expr/calls.rs` lowerer is [`CallConvention::Fast`]. The
//! linkage is the one input that is a property of the build, so it is asked
//! here beside the verdict.

use axle_common::abi::LLVM_CALLCONV_FAST;
use axle_hir::{CallConvention, FunctionId, HirFunction};

use axle_codegen_llvm_kernel::annotate;
use axle_codegen_llvm_kernel::ir::CallSite;

use crate::hir_codegen::{read, ProgramCodegen};
use crate::units::BodyRole;

/// Whether `f` may carry `fastcc`: sema's [`CallConvention::Fast`] verdict, on
/// a body of internal linkage. An owned body of a split build stays `ccc`,
/// being called across object files through a declaration.
pub(in crate::hir_codegen) fn is_fastcc_eligible(
    cg: &ProgramCodegen<'_, '_>,
    f: &HirFunction,
) -> bool {
    has_internal_linkage(cg, f) && read::function::call_convention(f) == CallConvention::Fast
}

/// The two ways a body ends up `internal`: the whole-program knob, and a
/// replicated role in a split build. The unit's plan is asked as well as the
/// knob because an owned body of a split build stays external.
///
/// Also the first question a signature-shaping decision asks: a relocatable
/// bitcode blob (stdlib, runtime) forces the knob off and owns every body, so
/// it never ships an ABI its linkers do not declare.
pub(in crate::hir_codegen) fn has_internal_linkage(
    cg: &ProgramCodegen<'_, '_>,
    f: &HirFunction,
) -> bool {
    cg.opts.internal_linkage_default
        || cg.opts.unit.bodies.role(f.id.index()) == BodyRole::Replicated
}

/// The convention an eligible definition earns, `None` for the default `ccc`.
/// Answered rather than attached, so it travels on the declaration's one
/// attribute plan.
pub(in crate::hir_codegen) fn decl_conv(
    cg: &ProgramCodegen<'_, '_>,
    f: &HirFunction,
) -> Option<u32> {
    is_fastcc_eligible(cg, f).then_some(LLVM_CALLCONV_FAST)
}

/// Stamp `fastcc` on a direct call whose callee is eligible: the mirror of
/// [`decl_conv`].
pub(in crate::hir_codegen) fn apply_to_call_site<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    site: CallSite<'ctx>,
    callee: FunctionId,
) {
    if let Some(f) = read::function::definition(cg, callee) {
        if is_fastcc_eligible(cg, f) {
            annotate::set_call_site_conv(site, LLVM_CALLCONV_FAST);
        }
    }
}

//! LLVM calling-convention policy — `fastcc` on internal, non
//! address-taken free functions.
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
//! Eligibility reads sema's [`HirProgram::address_taken`]: a function reached
//! through a trait-dispatch slot, a `spawn` thunk or an `async` resume is
//! called with `ccc`. It is restricted to
//! `HirFunctionKind::Free` because constructors, destructors, methods and
//! static methods are called through `ccc` paths outside the `expr/calls.rs`
//! lowerer (`new`, `super(...)`, scope-exit destructors, the dispatch switch),
//! while a free function that is not address-taken is reached only through it.

use axle_common::abi::LLVM_CALLCONV_FAST;
use axle_hir::{FunctionId, HirFunction, HirFunctionKind};

use axle_codegen_kernel::annotate;
use axle_codegen_kernel::ir::CallSite;

use crate::hir_codegen::{read, ProgramCodegen};
use crate::units::BodyRole;

/// Whether `f` may carry `fastcc`: an internal-linkage, non-address-taken free
/// function that is neither native nor `main`. An owned body of a split build
/// stays `ccc`, being called across object files through a declaration.
pub(in crate::hir_codegen) fn is_fastcc_eligible(
    cg: &ProgramCodegen<'_, '_>,
    f: &HirFunction,
) -> bool {
    has_internal_linkage(cg, f)
        && !read::function::is_native(f)
        && !f.is_program_entry()
        && matches!(read::function::kind(f), HirFunctionKind::Free)
        && !read::function::address_taken(cg, f.id)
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

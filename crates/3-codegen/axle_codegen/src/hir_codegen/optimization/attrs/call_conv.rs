//! LLVM calling-convention policy — `fastcc` on internal, non
//! address-taken free functions.
//!
//! Entry: the callee's [`HirFunction`], plus the `CallSite` for a direct
//! call. Exit: the declaration's convention as a plan value
//! ([`decl_conv`]), or `fastcc` stamped on the call site when eligible, the
//! default `ccc` left untouched otherwise.
//!
//! **Symmetry is the whole point.** A calling-convention mismatch
//! between a function's definition and any of its call sites is
//! undefined behaviour, so `fastcc` reaches the declaration
//! ([`decl_conv`], `functions/declare.rs`) AND every direct call
//! site ([`apply_to_call_site`], `expr/calls.rs`) through the single
//! predicate [`is_fastcc_eligible`] — never one without the other.
//!
//! Eligibility reads sema's stamped [`HirProgram::address_taken`]
//! (CONV-001): a function reached through a `trait_dispatch_rows` slot, a
//! `spawn` thunk, or an `async` resume is called by codegen / the
//! runtime with `ccc`, so it is excluded. The predicate further
//! restricts to `HirFunctionKind::Free` because constructors,
//! destructors, methods and static methods are invoked through direct
//! `ccc` paths outside the `expr/calls.rs` call lowerer (the `new`
//! allocation ctor call, `super(...)`, the scope-exit destructor calls,
//! the trait-dispatch switch), which this policy does not stamp — a free
//! function that is not address-taken is reached *only* through
//! `expr/calls.rs`, so its decl↔call convention stays symmetric.

use axle_common::abi::LLVM_CALLCONV_FAST;
use axle_hir::{FunctionId, HirFunction, HirFunctionKind};

use axle_codegen_kernel::annotate;
use axle_codegen_kernel::ir::CallSite;

use crate::hir_codegen::{read, ProgramCodegen};
use crate::units::BodyRole;

/// `true` when `f` may carry the LLVM `fastcc` convention: an
/// `Internal`-linkage, non-address-taken free function that is neither
/// native nor `main`. Internal for either of the two reasons a body is: the
/// `internal_linkage_default` build knob (a whole-program module), or a
/// replicated role in a split build, where the body is a definition in every
/// unit. An owned body of a split build stays `ccc` — it is called across
/// object files through a declaration. Both the declaration and every direct
/// call site gate on this identical predicate so the convention stays
/// symmetric.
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

/// The two ways a body ends up `internal` in the module being emitted: the
/// whole-program build knob, and a replicated role in a split build, where
/// the body is a definition in every unit. An owned body of a split build is
/// reached from another object file through a declaration and stays external,
/// which is why the unit's plan is asked rather than the knob alone.
///
/// Also the question a signature-shaping decision asks first: a relocatable
/// bitcode blob (the stdlib and runtime build) forces the knob off and owns
/// every body, so nothing it emits answers `true` — which is what keeps it
/// from shipping an ABI its linkers do not declare.
pub(in crate::hir_codegen) fn has_internal_linkage(
    cg: &ProgramCodegen<'_, '_>,
    f: &HirFunction,
) -> bool {
    cg.opts.internal_linkage_default
        || cg.opts.unit.bodies.role(f.id.index()) == BodyRole::Replicated
}

/// The calling convention an eligible function *definition* earns, or `None`
/// for the LLVM default `ccc`.
///
/// Answered rather than attached, so it travels on the declaration's one
/// attribute plan instead of landing through a second door.
pub(in crate::hir_codegen) fn decl_conv(
    cg: &ProgramCodegen<'_, '_>,
    f: &HirFunction,
) -> Option<u32> {
    is_fastcc_eligible(cg, f).then_some(LLVM_CALLCONV_FAST)
}

/// Stamp `fastcc` on a *direct call site* whose resolved callee is
/// eligible — the mirror of [`decl_conv`]. No-op when the callee is
/// unknown or ineligible, keeping the call `ccc`.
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

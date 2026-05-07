//! Pass 1: register the LLVM function for each `HirFunction`.
//! Signature only — bodies are emitted in pass 2 via
//! [`super::emit_body`].

use super::super::optimization::fn_attrs;
use super::super::optimization::param_attrs::{aliasing, nullness};
use super::super::{inline_hint, param_attrs, ProgramCodegen};
use super::return_policy::effective_return_type;
use crate::error::CodegenError;
use axle_hir::{HirFunction, HirType};

/// Register the LLVM function for a `HirFunction`. Stores the
/// resulting `FunctionValue` in `ProgramCodegen.functions`, indexed by
/// the same position `HirProgram.functions` uses.
pub(in crate::hir_codegen) fn declare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let effective_return = effective_return_type(f);
    let param_types: Vec<HirType> = f.params.iter().map(|p| p.ty.clone()).collect();
    let fn_ty = cg
        .mcg
        .type_mapper
        .function_type(&effective_return, &param_types)?;
    let llvm_fn = cg.mcg.module.add_function(&f.name, fn_ty, None);
    inline_hint::apply_if_trivial(cg.context, llvm_fn, f);
    // Audit-opt P1.7: layer `inlinehint` over slightly-bigger
    // helpers (audit 3.2.22). The legacy `inline_hint` keeps
    // emitting `alwaysinline` on the strict trivial shape; this
    // adds a soft suggestion for short multi-stmt bodies.
    fn_attrs::apply(cg.context, llvm_fn, f);
    param_attrs::apply(cg.context, llvm_fn, &f.params);
    // Audit-opt P1.1: derive nonnull / noundef from the HIR
    // ownership type (3.2.1, 3.2.8). Runs alongside the legacy
    // `param_attrs::apply` (the @noalias path) which keeps
    // emitting per-annotation noalias until P1.2 widens the rule.
    nullness::apply(cg.context, llvm_fn, &f.params);
    // Audit-opt P1.2: widen `noalias` to every `own<T>` parameter
    // (audit 3.2.4). The Axle borrow / ownership checker forbids
    // passing the same pointer through two `own` params at one
    // call site, so the LLVM-level invariant holds by construction.
    aliasing::apply(cg.context, llvm_fn, &f.params);
    apply_nounwind_if_pure(cg, llvm_fn, f);
    cg.mcg.declare_function(llvm_fn);
    Ok(())
}

/// Attach LLVM's `nounwind` function attribute when sema's
/// `may_throw` analysis proved this function never propagates an
/// exception. Without the attribute, every call site downstream
/// must assume the callee may unwind — blocking inlining
/// decisions, fold-across-call CSE, and unwind-table elision.
///
/// The attribute is propagated **only** for non-native functions
/// absent from `program.may_throw`; native FFI bodies are
/// conservatively kept on the may-throw side (sema marks them
/// as such), and missing analysis (empty may_throw set on a
/// pre-pass HIR) means leave the attribute off.
fn apply_nounwind_if_pure<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if f.is_native {
        return;
    }
    if cg.hir.may_throw_for(f.id) {
        return;
    }
    let nounwind_kind = inkwell::attributes::Attribute::get_named_enum_kind_id("nounwind");
    if nounwind_kind != 0 {
        let attr = cg.context.create_enum_attribute(nounwind_kind, 0);
        llvm_fn.add_attribute(inkwell::attributes::AttributeLoc::Function, attr);
    }
}

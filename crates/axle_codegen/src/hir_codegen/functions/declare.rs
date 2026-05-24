//! Pass 1: register the LLVM function for each `HirFunction`.
//! Signature only — bodies are emitted in pass 2 via
//! [`super::emit_body`].

use super::super::ctx::attr;
use super::super::optimization::param_attrs::{aliasing, annotated as param_attrs, nullness};
use super::super::optimization::{fn_attrs, inline_hint};
use super::super::ProgramCodegen;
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
    let param_types: Vec<&HirType> = f.params.iter().map(|p| &p.ty).collect();
    let fn_ty = cg
        .mcg
        .type_mapper
        .function_type(&effective_return, &param_types)?;
    let linkage = if cg.opts.internal_linkage_default
        && !f.is_native
        && f.name != axle_common::abi::fn_name::MAIN
    {
        Some(inkwell::module::Linkage::Internal)
    } else {
        None
    };
    // `@link_name("X")` overrides the LLVM symbol name with `X` — the
    // function is resolved by the system linker against an external
    // (libc / libm) export instead of through the standard
    // `__axle_stdlib_*` mangling. The stdlib build rewrites the HIR
    // name pre-codegen via `rewrite_stdlib_names`, but user programs
    // declare `@link_name("sincos") native fn libm_sincos(...)` and
    // sema keeps `link_name` separate from `name`. Without honouring
    // it here the user binary would emit a call to the bare-name
    // symbol (`libm_sincos`) which the linker can't resolve.
    let llvm_name = f.link_name.as_deref().unwrap_or(&f.name);
    let llvm_fn = cg.mcg.module.add_function(llvm_name, fn_ty, linkage);
    apply_target_attrs(cg, llvm_fn);
    inline_hint::apply_if_trivial(cg.context, llvm_fn, f);
    // `inlinehint` over slightly-bigger helpers — `inline_hint`
    // keeps emitting `alwaysinline` on the strict trivial shape;
    // `fn_attrs` layers a soft suggestion for short multi-stmt bodies.
    fn_attrs::apply(cg.context, llvm_fn, f);
    param_attrs::apply(cg.context, llvm_fn, &f.params);
    // Derive `nonnull` / `noundef` from the HIR ownership type.
    // Runs alongside `param_attrs::apply`, which emits the
    // user-annotated `@noalias`.
    nullness::apply(cg.context, llvm_fn, &f.params);
    // Widen `noalias` to every `own<T>` parameter. The Axle borrow /
    // ownership checker forbids passing the same pointer through two
    // `own` params at one call site, so the LLVM invariant holds by
    // construction.
    aliasing::apply(cg.context, llvm_fn, &f.params);
    apply_nounwind_if_pure(cg, llvm_fn, f);
    apply_purity_attrs(cg, llvm_fn, f);
    cg.mcg.declare_function(llvm_fn);
    Ok(())
}

/// Stamp `"target-cpu"` / `"target-features"` from `cg.opts`. No-op
/// at `-O0` (both fields `None`).
fn apply_target_attrs<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
) {
    if let Some(cpu) = &cg.opts.target_cpu {
        attr::api::add_fn_string(cg.context, llvm_fn, "target-cpu", cpu);
    }
    if let Some(feats) = &cg.opts.target_features {
        attr::api::add_fn_string(cg.context, llvm_fn, "target-features", feats);
    }
}

/// Stamp `nofree` / `nosync` (and the `memory(none)` proxy via
/// `readnone` once inkwell exposes the typed builder) on functions
/// the sema-side `analysis::purity` proved pure. Conservatively
/// silent when the analysis didn't classify this function — the
/// pre-pass `HirProgram::purity` only carries entries that classify
/// as `MemoryEffect::None` today.
fn apply_purity_attrs<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if f.is_native {
        return;
    }
    let Some(info) = cg.hir.purity.get(&f.id) else {
        return;
    };
    if info.no_free {
        attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_NOFREE);
    }
    if info.no_sync {
        attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_NOSYNC);
    }
    // Project the typed `memory(...)` summary onto LLVM's single-bit
    // enum attributes. inkwell 0.9 lacks the typed `MemoryEffects`
    // builder — `readnone` / `readonly` / `writeonly` are still
    // accepted by every supported LLVM version as the conservative
    // coarse form. When inkwell ships `MemoryEffects` each branch
    // becomes a one-line swap.
    //
    // `ArgMemRead` / `ArgMemWrite` / `InaccessibleMem` have no single
    // enum equivalent — they need the typed builder; deliberately
    // leave them as no-op (LLVM treats the absent attribute as the
    // conservative full r/w). `Unknown` is the default and means
    // "don't claim anything".
    use axle_hir::analysis::MemoryEffect;
    match info.memory_effect {
        MemoryEffect::None => {
            attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_READNONE);
        }
        MemoryEffect::ReadOnly | MemoryEffect::ArgMemRead => {
            attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_READONLY);
        }
        MemoryEffect::WriteOnly | MemoryEffect::ArgMemWrite => {
            attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_WRITEONLY);
        }
        MemoryEffect::InaccessibleMem | MemoryEffect::Unknown => {}
    }
    // Termination flags drive `willreturn` / `mustprogress`. Filled
    // by `analysis::termination`.
    if let Some(term) = cg.hir.termination.get(&f.id) {
        if term.will_return {
            attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_WILLRETURN);
        }
        if term.must_progress {
            attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_MUSTPROGRESS);
        }
    }
}

/// Attach LLVM's `nounwind` function attribute. Without it every
/// call site downstream must assume the callee may unwind —
/// blocking inlining decisions, fold-across-call CSE, and
/// unwind-table elision.
///
/// Two sources of `nounwind`:
///
/// - **Native FFI fns** (`is_native`) are *always* `nounwind`, on
///   two independent grounds: (1) Axle has no LLVM-level unwinding —
///   a "throw" from a native shim stashes a thread-local and
///   **returns normally** (the polling model, see
///   `exceptions::post_call_check`); the `throws` clause drives that
///   poll, never stack unwinding. (2) `#[axle_native]` expands to a
///   plain `extern "C"` fn, and since Rust 1.81 a `panic!` inside an
///   `extern "C"` fn **aborts** the process — it cannot unwind out
///   across the boundary. So `nounwind` holds in every build
///   profile, not just `panic = "abort"` release builds.
/// - **Axle fns** absent from `program.may_throw`. A missing
///   analysis (empty set on a pre-pass HIR) leaves the attribute
///   off, conservatively.
fn apply_nounwind_if_pure<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if f.is_native {
        attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_NOUNWIND);
        return;
    }
    if cg.callee_may_throw(f.id) {
        return;
    }
    attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_NOUNWIND);
}

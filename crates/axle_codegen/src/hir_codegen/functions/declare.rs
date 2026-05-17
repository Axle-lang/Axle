//! Pass 1: register the LLVM function for each `HirFunction`.
//! Signature only — bodies are emitted in pass 2 via
//! [`super::emit_body`].

use super::super::ctx::attr;
use super::super::optimization::param_attrs::{aliasing, legacy as param_attrs, nullness};
use super::super::optimization::{fn_attrs, inline_hint};
use super::super::ProgramCodegen;
use super::return_policy::effective_return_type;
use crate::error::CodegenError;
use axle_hir::{HirFunction, HirType};
use inkwell::module::Linkage;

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
    // Mark every non-native Axle function `Linkage::Internal` except
    // `main`, the program entry point that the C runtime needs to
    // resolve externally. Internal lets LLVM IPA reason about call
    // sites globally (better inlining / dead-arg-elim / specialisation)
    // and lets lld strip unused definitions in the final binary.
    let linkage = if f.is_native || f.name == "main" {
        None
    } else {
        Some(Linkage::Internal)
    };
    let llvm_fn = cg.mcg.module.add_function(&f.name, fn_ty, linkage);
    inline_hint::apply_if_trivial(cg.context, llvm_fn, f);
    // `inlinehint` over slightly-bigger helpers — `inline_hint`
    // keeps emitting `alwaysinline` on the strict trivial shape;
    // `fn_attrs` layers a soft suggestion for short multi-stmt bodies.
    fn_attrs::apply(cg.context, llvm_fn, f);
    param_attrs::apply(cg.context, llvm_fn, &f.params);
    // Derive `nonnull` / `noundef` from the HIR ownership type.
    // Runs alongside `param_attrs::apply`, which still emits
    // per-annotation `noalias`.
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
    // `memory(none)` (audit 3.2.14) needs the typed-attribute kind
    // ID — inkwell 0.5 exposes it via the legacy `readnone` enum
    // attribute, which LLVM still accepts as the conservative
    // single-bit form. Once inkwell ships the `MemoryEffects`
    // builder we'll switch to the typed `memory(none)`.
    if matches!(info.memory_effect, axle_hir::analysis::MemoryEffect::None) {
        attr::api::add_fn_enum(cg.context, llvm_fn, attr::names::FN_READNONE);
    }
    // Termination flags drive `willreturn` / `mustprogress` (audit
    // 3.2.17, 3.2.18). Filled by `analysis::termination`.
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

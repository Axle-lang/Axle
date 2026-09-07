//! Pass 2: register the LLVM function signature for each
//! `HirFunction`. Signature only — bodies are emitted in pass 3 via
//! [`super::emit_body`]. (Pass 1 declares the user struct types — see
//! [`crate::hir_codegen::decl_types`].)

use super::return_policy::effective_return_type;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::attr;
use crate::hir_codegen::optimization::attrs::call_conv;
use crate::hir_codegen::optimization::param_attrs::{
    annotated, dereferenceable, nullness, ref_attrs,
};
use crate::hir_codegen::optimization::{fn_attrs, inline_hint, return_attrs, runtime_attrs};
use crate::hir_codegen::{read, ProgramCodegen};
use axle_codegen_kernel::{apply_fn_attr, apply_fn_memory_effect, apply_fn_string, AttrKind};
use axle_hir::{HirFunction, HirType};

/// Register the LLVM function for a `HirFunction`. Stores the
/// resulting `FunctionValue` in `ProgramCodegen.functions`, indexed by
/// the same position `HirProgram.functions` uses.
pub(in crate::hir_codegen) fn declare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    index: usize,
    f: &'hir HirFunction,
) -> Result<(), CodegenError> {
    let effective_return = effective_return_type(f);
    // Which parameters the signature carries is the receiver's ABI contract,
    // declared by the sema pass that gave the function its receiver — not
    // something recoverable from the symbol's spelling. A synthetic `self` the
    // native shim allocates rather than receives is the one shape the HIR holds
    // and the signature drops; `read::function::abi_params` is the single
    // answer, shared with the body's parameter binding so the declared slots
    // and the bound slots come from one fact.
    let effective_params = read::function::abi_params(f);
    let param_types: Vec<&HirType> = effective_params.iter().map(|p| &p.ty).collect();
    // A function-value target (`closure_env.is_some()`) takes the closure
    // calling convention `ret (params…, ptr env)` — the env is the
    // trailing parameter, so the user parameters keep their natural LLVM
    // slots and the param-position attribute stamps below need no offset.
    // Every other function keeps its bare signature.
    let fn_ty = if f.closure_env.is_some() {
        cg.mcg
            .type_mapper
            .closure_code_fn_type(&effective_return, &param_types)?
    } else {
        cg.mcg
            .type_mapper
            .function_type(&effective_return, &param_types)?
    };
    // An `extern "C"` **export** is the whole point of being external: this
    // program defines the symbol so something outside it can call it, and a
    // symbol the linker cannot see is not one. `main` is the same case by a
    // different name, and an `extern "C"` declaration has no definition here at
    // all.
    // A replicated body is defined in every codegen unit, so `internal` is what
    // keeps K copies from being K definitions of one symbol.
    let replicated = cg.opts.unit.bodies.role(index) == crate::units::BodyRole::Replicated;
    let linkage = if replicated
        || (cg.opts.internal_linkage_default
            && !f.is_native
            && !f.c_export
            && !f.is_program_entry())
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
    // declare `@link_name("sincos") extern "C" fn libm_sincos(...)` and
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
    // Param-position attributes index by LLVM slot, so they need the
    // post-`skip(1)` slice — passing `&f.params` after dropping
    // self would attach attrs intended for `self` onto the *next*
    // slot (the first real user arg).
    //
    // `annotated::apply` reads `abi_attrs.noalias` (decided wholly in
    // sema — the source `@noalias` annotation OR-ed with the structural
    // lone-`own`-pointer rule) and stamps LLVM `noalias` on each
    // pointer slot. `nullness::apply` reads `abi_attrs.nonnull` /
    // `noundef`. Both are pure projections of sema's stamp — codegen
    // derives no aliasing or nullness fact from the HIR type here.
    annotated::apply(cg.context, llvm_fn, effective_params)?;
    nullness::apply(cg.context, llvm_fn, effective_params)?;
    // `dereferenceable(size_of(pointee))` on the non-null pointer params
    // whose pointee is a sized, live user class — reads the same
    // `abi_attrs.nonnull` stamp plus the class layout (`resolve_struct_type`
    // + the kernel's `AbiLayout`); no HIR-shape fact derived here.
    dereferenceable::apply(cg, llvm_fn, effective_params)?;
    // `readonly` / `nocapture` from sema's `param_ref_attrs` writes-through
    // + escape proof. Both ride `HirParameter.abi_attrs`; codegen only
    // reads the bits and stamps the LLVM attribute on the pointer slot.
    ref_attrs::apply(cg.context, llvm_fn, effective_params)?;
    // Return-position `nonnull` / `noundef` (mirror of `nullness` on the
    // result slot) plus `noalias` when sema proved the body returns a
    // fresh allocation (`returns_fresh_alloc`). Both are pure projections
    // of sema stamps. `f.may_throw` gates the nullness half off: a throwing
    // function returns `undef` on its unwind edge, so `noundef` there would
    // be a self-broken contract (see `return_attrs`). Native (`@link_name`)
    // declarations are excluded: a foreign body's return-nullness /
    // freshness is the FFI author's contract, not a fact codegen should
    // assert (a fallible allocator wrapper would be typed `Nullable<T>`,
    // and `returns_fresh` leaves a bodyless native decl `false` anyway).
    if !f.is_native {
        return_attrs::apply(
            cg.context,
            llvm_fn,
            &effective_return,
            *f.returns_fresh_alloc,
            f.may_throw,
        );
        // `dereferenceable(size_of(pointee))` on the result slot — the
        // return-position mirror of `dereferenceable::apply` above, off
        // the same class layout and the same live-pointee filter.
        return_attrs::apply_dereferenceable(cg, llvm_fn, &effective_return, f);
    }
    apply_nounwind_if_pure(cg, llvm_fn, f);
    apply_purity_attrs(cg, llvm_fn, f);
    apply_native_readonly_query(cg, llvm_fn, f, llvm_name);
    apply_cold_attr(cg, llvm_fn, f);
    // `fastcc` on an internal, non-address-taken free function. Stamped
    // symmetrically here and on every direct call site (`expr::calls`);
    // a decl↔call convention mismatch is UB, so both gate on the same
    // `is_fastcc_eligible` predicate reading sema's `address_taken`.
    call_conv::apply_to_decl(cg, llvm_fn, f);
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
        apply_fn_string(
            cg.context,
            llvm_fn,
            axle_codegen_kernel::LL_ATTR_TARGET_CPU,
            cpu,
        );
    }
    if let Some(feats) = &cg.opts.target_features {
        apply_fn_string(
            cg.context,
            llvm_fn,
            axle_codegen_kernel::LL_ATTR_TARGET_FEATURES,
            feats,
        );
    }
}

/// Stamp `nofree` / `nosync`, the typed LLVM 18 `memory(...)` summary,
/// and the termination flags (`willreturn` / `mustprogress`) on the
/// functions `hir_analyses::purity` classified (plus the call-graph
/// `nofree` `hir_analyses::nofree` raises). The `memory_effect` field
/// carries `None` / `ReadOnly` / `WriteOnly` / `ArgMem*` — each packed
/// directly by `add_fn_memory_effect`. Conservatively silent when the
/// analysis has no entry for this function (default = full read/write).
///
/// A **native** (`@link_name`) declaration is stamped only when the purity
/// pass's per-symbol whitelist vouched for its effects (a catalogued pure
/// libm op or string reader); every other native has no `purity` entry, so
/// the `let Some(info) else return` below leaves it with just the
/// `nounwind` stamped upstream.
fn apply_purity_attrs<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
) {
    let Some(info) = read::function::purity(cg, f.id) else {
        return;
    };
    if info.no_free {
        apply_fn_attr(cg.context, llvm_fn, AttrKind::Nofree);
    }
    if info.no_sync {
        apply_fn_attr(cg.context, llvm_fn, AttrKind::Nosync);
    }
    // Project the typed `memory(...)` summary onto LLVM 18's
    // structured `memory` attribute. The legacy `readnone` /
    // `readonly` / `writeonly` fn-level enums were rejected by the
    // verifier from LLVM 16 onwards (the fuzz harness caught the
    // resulting "Attribute 'X' does not apply to functions!" verify
    // miss). `add_fn_memory_effect` consumes the sema-side
    // `MemoryEffect` directly and packs the location/access bits
    // like `MemoryEffects::toIntValue` — `InaccessibleMem` /
    // `Unknown` no-op (default = full r/w, the conservative shape).
    if let Some(spec) = attr::api::memory_effect_spec(info.memory_effect) {
        apply_fn_memory_effect(cg.context, llvm_fn, spec);
    }
    // Termination flags drive `willreturn` / `mustprogress`. Filled
    // by `analysis::termination`.
    if let Some(term) = read::function::termination(cg, f.id) {
        if term.will_return {
            apply_fn_attr(cg.context, llvm_fn, AttrKind::Willreturn);
        }
        if term.must_progress {
            apply_fn_attr(cg.context, llvm_fn, AttrKind::Mustprogress);
        }
    }
}

/// Stamp the read-only purity summary on a *native* (`@link_name`)
/// declaration whose linked symbol is a catalogued pure query.
///
/// A native FFI fn has no analysed body, so [`apply_purity_attrs`]
/// (which reads `hir.purity`) is silent on it and only `nounwind` is
/// stamped upstream. But the runtime queries whose effect IS known —
/// e.g. `axle_string_byte_len`, the O(1) `i64` length-header read every
/// `HashMap<string, V>` probe issues — are catalogued in
/// [`runtime_attrs`]. Consulting that catalogue by the linked symbol
/// stamps `readonly` (LLVM 18 `memory(read)`) / `willreturn` / `nofree`
/// so the optimiser can CSE the repeated header loads and hoist the
/// loop-invariant one. The catalogue is the single source of truth
/// shared with the `declare_runtime_fn` path (CONV-005/007).
///
/// The gate is `readonly`-only: the allocator / mutating rows never
/// apply to a foreign binding, so the `malloc` / `calloc` / `free` libc
/// bindings (also native fns) are left untouched.
fn apply_native_readonly_query<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
    llvm_name: &str,
) {
    if !f.is_native {
        return;
    }
    runtime_attrs::apply_if_readonly_query(cg.context, llvm_name, llvm_fn);
    // Same catalogue, allocating side: a native stdlib string producer
    // (`__stringRepeat` / `__txtFormatDecimal`) earns its `noalias` / `nofree`
    // / `willreturn` here — its bodyless declaration is silent to the sema
    // purity pass, so only `nounwind` was stamped upstream.
    runtime_attrs::apply_if_native_producer(cg.context, llvm_name, llvm_fn);
}

/// Stamp the LLVM `cold` attribute on a user function whose body
/// exits via `throw` on every path (an error-reporting helper that
/// never returns normally). Read off `HirProgram::cold_functions`,
/// populated by sema's `hir_analyses::cold_fn`. The optimiser then
/// sinks the function out of line and weights branches reaching it as
/// unlikely. Native fns never carry it — they have no analysed body.
fn apply_cold_attr<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if f.is_native {
        return;
    }
    if read::function::is_cold(cg, f.id) {
        apply_fn_attr(cg.context, llvm_fn, AttrKind::Cold);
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
        apply_fn_attr(cg.context, llvm_fn, AttrKind::Nounwind);
        return;
    }
    if cg.callee_may_throw(f.id) {
        return;
    }
    apply_fn_attr(cg.context, llvm_fn, AttrKind::Nounwind);
}

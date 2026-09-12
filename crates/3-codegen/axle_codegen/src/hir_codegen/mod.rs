//! Code generator that consumes [`HirProgram`] directly.
//!
//! Three passes:
//!   1. Declare LLVM struct types for every user type (see
//!      [`decl_types`]).
//!   2. Declare the LLVM signature of every `HirFunction`.
//!   3. Emit each function body — expression and statement dispatchers
//!      are exhaustive over every `HirExprKind` / `HirStmtKind`.
//!
//! Runtime symbols (`__axle_throw`, arena/refcount helpers, stdlib
//! `__axle_stdlib_*` externs) are declared lazily on first use by
//! the lowerers — see [`misc`] and [`builtins`].
//!
//! The carrier types (`ProgramCodegen`, `EmitState`, `EmitFnCtx`,
//! and the side-table enums) live in [`ctx`]; this module re-exports
//! them at the `super::*` paths so sub-modules can `use super::Foo`
//! instead of naming the carrier sub-tree explicitly.
//!
//! # Naming convention: `lower_*` vs `emit_*`
//!
//! Function prefixes follow a strict rule that's enforced socially
//! (no CI watchdog — grep is the regression guard):
//!
//! - **`lower_*`** — HIR → LLVM value. Returns `BasicValueEnum`,
//!   `FunctionValue`, or another concrete LLVM type the caller
//!   threads into subsequent IR. Examples: `lower_expr`,
//!   `lower_call`, `lower_abs`, `lower_print`.
//!   **Dispatcher exception**: per-`HirStmtKind` handlers
//!   (`lower_break`, `lower_continue`, `lower_if`, `lower_return`,
//!   `lower_switch`) are also named `lower_<stmt>` even though
//!   they return `()` — dispatcher consistency trumps the strict
//!   rule because every entry in [`stmt::dispatcher::lower`] maps
//!   `HirStmtKind::Return => lower_return(…)`.
//!
//! - **`emit_*`** — pure side-effect on the builder. Returns
//!   `Result<(), CodegenError>` or `()`. Reserved for helpers
//!   below the dispatcher layer that emit IR without producing a
//!   threaded value. Examples: `emit_print_arg`, `emit_cleanup`,
//!   `emit_arena_rewind_if_used`, `emit_function_exit`.
//!
//! If grep ever shows `fn emit_* … -> BasicValueEnum` (or any
//! non-unit return), rename it to `lower_*`.

// Every sub-module is crate-internal: the public surface of
// `axle_codegen::hir_codegen` is the `compile_hir_to_module*`
// free functions re-exported below. Down-stream crates that need
// to drive codegen go through `Compiler` in the crate root.
pub(crate) mod aggregates;
pub(crate) mod alloc;
pub(crate) mod array_storage;
pub(crate) mod assignment;
pub(crate) mod builtins;
pub(crate) mod closures;
pub(crate) mod concurrency;
mod ctx;
pub(crate) mod decl_types;
pub(crate) mod exceptions;
pub(crate) mod exit;
pub(crate) mod expr;
pub(crate) mod functions;
pub(crate) mod loops;
pub(crate) mod mem;
pub(crate) mod nullable;
pub(crate) mod ops;
pub(crate) mod optimization;
pub(crate) mod read;
pub(crate) mod rtti_tag;
pub(crate) mod runtime;
pub(crate) mod shared_state;
pub(crate) mod slot;
pub(crate) mod spill;
pub(crate) mod stmt;
pub(crate) mod termination;
pub(crate) mod types;
pub(crate) mod types_callable;
pub(crate) mod vector_builtins;

// Flattened re-exports of nested codegen submodules. Many call
// sites in this crate reach lowerers through `super::<name>` rather
// than the full `super::<group>::<name>` path; the aliases below
// keep both spellings valid and let the file tree be reorganised
// without churning every call site. New imports should prefer the
// canonical nested path (`super::expr::numeric`, …).
#[allow(unused_imports)]
pub(crate) use alloc::{free as free_stmt, heap as allocation, refcount, stack as alloca};

#[allow(unused_imports)]
pub(crate) use expr::{
    calls, casts, control, dispatcher as dispatch_expr, logic, match_expr, numeric, range_value,
    rtti, strings, stubs, super_call,
};
#[allow(unused_imports)]
pub(crate) use runtime::{call_builder as runtime_call, synchronized};
#[allow(unused_imports)]
pub(crate) use stmt::dispatcher as dispatch_stmt;

// Carrier / side-table types are re-exported at the `hir_codegen::*`
// level so sub-modules write `use super::ProgramCodegen` instead of
// `use super::ctx::ProgramCodegen`. The trade-off is deliberate:
// internal reorganisations of `ctx/` cost zero call-site churn,
// against a slightly wider crate namespace surface.
pub(crate) use ctx::{
    ArenaGlobals, ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen,
};

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;

use axle_codegen_kernel::ir::Context;
use axle_codegen_kernel::module::Module;

use crate::config::OptLevel;
use crate::error::CodegenError;
use crate::units::UnitPlan;

/// Codegen tunables threaded into [`ProgramCodegen`]. Defaults
/// reproduce the pre-knob behaviour byte-for-byte.
#[derive(Debug, Default, Clone)]
pub struct CodegenOptions {
    pub internal_linkage_default: bool,
    /// `"target-cpu"` string attribute stamped on every fn. `None`
    /// at `-O0` to keep unoptimised builds host-independent.
    pub target_cpu: Option<String>,
    /// `"target-features"` string attribute. Paired with `target_cpu`.
    pub target_features: Option<String>,
    /// The requested optimisation level, propagated so IR emission can
    /// gate transforms whose payoff depends on the LLVM pass pipeline
    /// (e.g. the loop-invariant divisor magic-multiply, which only wins
    /// once LICM hoists its prep — see `OptLevel::wants_runtime_div_magic`).
    /// Defaults to `O0`, so those transforms stay off unless explicitly
    /// enabled.
    pub opt_level: OptLevel,
    /// True when it is safe to emit a call to the `axle_sdiv_magic` linkonce
    /// native-IR leaf (the loop-invariant divisor magic-multiply). Two
    /// conditions, both required:
    /// - **host target** — `import_native_ir` folds the leaf only on a host
    ///   target; a cross target would leave the call to pull the monolithic
    ///   `libaxle_runtime.a` object and clash with the folded `runtime.bc`.
    /// - **not Win64** — the leaf returns `{ i64, i64 }`, which SysV (Linux)
    ///   and AAPCS (AArch64) return in two GP registers, matching codegen's IR
    ///   return type; the x86-64 Windows C ABI returns a 16-byte struct via a
    ///   hidden `sret` pointer, so `rustc`'s leaf definition and codegen's
    ///   `{i64,i64}` call would disagree — a miscompile. Codegen has no `sret`
    ///   path, so the magic is confined to the register-pair-return targets.
    ///
    /// Defaults to `false`, so a caller that does not set it keeps those calls
    /// off.
    pub runtime_div_magic_ok: bool,
    /// The target this module is being emitted for, when the caller resolved
    /// one. `ProgramCodegen::new_with_opts` pins the module's triple and data
    /// layout from it **before** any IR exists, which is the only moment that
    /// choice can be made: LLVM bakes the ABI alignment into each load / store
    /// at instruction-creation time, so a layout installed afterwards leaves
    /// every already-emitted instruction carrying the earlier one's alignment.
    ///
    /// `None` means the host — the right answer for a native build and for
    /// every caller that never asked for a target.
    pub target: Option<crate::TargetSpec>,
    /// Which function bodies this module emits, and where the module-scope
    /// state the whole binary shares lives. Defaults to the whole program in
    /// one module with private state — the shape every emit path but a split
    /// binary build uses, and the shape that predates codegen units.
    pub unit: UnitPlan,
    /// Emit the profiler's entry / exit hooks into every function this module
    /// lowers.
    ///
    /// Default `false`, and `false` leaves the IR byte-identical to a build
    /// that has never heard of profiling: the hooks are the whole mechanism,
    /// so there is nothing to pay for when they are not emitted.
    pub profile: bool,
}

/// Compile an HIR program into a fresh LLVM module (empty stdlib metadata).
///
/// The caller owns the [`Context`] so multiple modules can share one.
pub fn compile_hir_to_module<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta(hir, context, module_name, &StdlibMetadata::with_defaults())
}

/// Like [`compile_hir_to_module`] but with explicit stdlib metadata
/// so the [`crate::abi_resolver::AbiResolver`] can route internal
/// roles through the metadata's `internal_functions` map.
pub fn compile_hir_to_module_with_meta<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta_and_opts(
        hir,
        context,
        module_name,
        meta,
        CodegenOptions::default(),
    )
}

/// Most-general entry point — also accepts [`CodegenOptions`].
pub fn compile_hir_to_module_with_meta_and_opts<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
    opts: CodegenOptions,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    let mut cg = ProgramCodegen::new_with_opts(context, module_name, meta.clone(), hir, opts)
        .map_err(|e| vec![e])?;
    cg.compile(hir)?;
    Ok(cg.into_module())
}

/// Shared fixtures for the codegen unit-test modules. Hosting the one
/// `(name, ret, stmts) -> HirFunction` builder here keeps the
/// per-construct test modules (`expr`, `ops`, `stmt`, `builtins`, …)
/// from each re-rolling their own copy.
#[cfg(test)]
pub(crate) mod test_support {
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirStmt, HirType};

    /// Free `HirFunction` named `name`, returning `ret`, whose body is
    /// `stmts` wrapped in a block. Analysis-phase fields take their
    /// pre-analysis defaults.
    pub(crate) fn fn_from_stmts(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: name.into(),
            return_type: ret,
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::HirProgram;

    use super::*;

    #[test]
    fn compile_empty_program_produces_empty_module() {
        let context = Context::new();
        let hir = HirProgram::new();
        let module = compile_hir_to_module(&hir, &context, "empty").expect("must compile");
        // Module verifies as valid LLVM IR.
        module
            .verify()
            .expect("empty module must verify as valid LLVM IR");
        // No functions emitted.
        assert!(module.first_function().is_none());
    }
}

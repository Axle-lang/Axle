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
//! instead of naming the carrier sub-tree explicitly. A future split
//! into `ProgramCtx` / `ModuleCtx` / `EmitState` (for stricter
//! borrow-lifetime separation) would land behind the same re-exports.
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
//!   `HirStmtKind::Foo => lower_foo(…)`.
//!
//! - **`emit_*`** — pure side-effect on the builder. Returns
//!   `Result<(), CodegenError>` or `()`. Reserved for helpers
//!   below the dispatcher layer that emit IR without producing a
//!   threaded value. Examples: `emit_print_arg`, `emit_cleanup`,
//!   `emit_arena_reset_if_used`, `emit_function_exit`.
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
pub(crate) mod concurrency;
mod ctx;
pub(crate) mod decl_types;
pub(crate) mod exceptions;
pub(crate) mod exit;
pub(crate) mod expr;
pub(crate) mod functions;
pub(crate) mod loops;
pub(crate) mod mem;
pub(crate) mod ops;
pub(crate) mod optimization;
pub(crate) mod runtime;
pub(crate) mod simd;
pub(crate) mod slot;
pub(crate) mod spill;
pub(crate) mod stmt;
pub(crate) mod termination;
pub(crate) mod types;

// ── Compat re-exports for the Phase J.1 reorg ────────────────────
// Sibling modules historically imported `super::numeric::*` etc.
// when these files lived flat at the root. After moving them under
// `expr/`, the canonical path is `super::expr::numeric::*` — but
// re-exporting at the parent level lets the existing 28 `super::foo`
// call sites keep working until they migrate organically. New
// imports should target `super::expr::*` directly.
// 2026-05 audit: `args` alias dropped — no remaining
// `super::args` call sites in the tree. Other aliases (`calls`,
// `casts`, …, `alloca`) stay because descendants still reach them
// via `super::Foo` (re-exported again at expr/stmt mod.rs).
#[allow(unused_imports)]
pub(crate) use expr::{
    calls, casts, control, dispatcher as dispatch_expr, logic, match_expr, numeric, range_value,
    rtti, strings, stubs, super_call,
};
// Phase J.2 — alloc/ aliases mirror the pre-reorg flat paths.
#[allow(unused_imports)]
pub(crate) use alloc::{free as free_stmt, heap as allocation, refcount, stack as alloca};
// Phase J.3 — runtime/ aliases.
#[allow(unused_imports)]
pub(crate) use runtime::{call_builder as runtime_call, synchronized};
// Phase J.5 — stmt/ alias.
#[allow(unused_imports)]
pub(crate) use stmt::dispatcher as dispatch_stmt;

// Re-export every carrier / side-table type at the
// `hir_codegen::*` level so sub-modules write
// `use super::ProgramCodegen` instead of
// `use super::ctx::ProgramCodegen`. Intentional trade-off:
// reduced churn during cross-cutting refactors of `ctx/`
// against the rename-spreading risk on internal renames.
// Adding a type here grows the crate's namespace surface
// by exactly one symbol.
pub(crate) use ctx::{
    ArenaGlobals, ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen,
};

use crate::error::CodegenError;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;
use inkwell::context::Context;
use inkwell::module::Module;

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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::HirProgram;

    #[test]
    fn compile_empty_program_produces_empty_module() {
        let context = Context::create();
        let hir = HirProgram::new();
        let module = compile_hir_to_module(&hir, &context, "empty").expect("must compile");
        // Module verifies as valid LLVM IR.
        module
            .verify()
            .expect("empty module must verify as valid LLVM IR");
        // No functions emitted.
        assert!(module.get_first_function().is_none());
    }
}

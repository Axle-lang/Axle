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
//! them at the legacy `super::*` paths so sub-modules' `use` lists
//! don't have to change. A future split would carve `ProgramCodegen`
//! further into `ProgramCtx` / `ModuleCtx` / `EmitState` for stricter
//! borrow-lifetime separation; that's queued.

pub mod aggregates;
mod alloca;
pub mod allocation;
mod args;
mod array_storage;
pub mod assignment;
pub mod builtins;
pub mod calls;
pub mod casts;
pub mod concurrency;
pub mod control;
mod ctx;
pub mod decl_types;
pub mod dispatch_expr;
pub mod dispatch_stmt;
pub mod exceptions;
mod exit;
pub mod free_stmt;
pub mod functions;
mod inline_hint;
pub mod logic;
pub mod loops;
pub mod match_expr;
pub mod mem;
pub mod numeric;
pub mod ops;
mod param_attrs;
pub mod refcount;
pub mod rtti;
pub mod runtime_call;
mod slot;
mod spill;
pub mod strings;
pub mod stubs;
pub mod super_call;
pub mod synchronized;
mod termination;
pub mod types;

// Re-export every carrier / side-table type at the
// `hir_codegen::*` level so 31+ sub-modules can write
// `use super::ProgramCodegen` instead of
// `use super::ctx::ProgramCodegen`. The audit's S-06 entry
// flagged this as a "namespace plat fragile" — a future
// rename inside ctx/ would break every consumer at once
// rather than only the module being renamed.
//
// **Intentional trade-off**: the reduced churn during cross-cutting
// refactors (e.g. the recent S-02 split where `program_codegen.rs`
// gained `resolve.rs` + `llvm_helpers.rs` siblings without touching
// any consumer) outweighs the rename-spreading risk. The re-export
// list is the single audit point — if a type is added here, the
// crate's namespace surface grew by exactly one symbol.
pub(crate) use ctx::{ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen};

use crate::error::CodegenError;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;
use inkwell::context::Context;
use inkwell::module::Module;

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
    let mut cg =
        ProgramCodegen::new(context, module_name, meta.clone(), hir).map_err(|e| vec![e])?;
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

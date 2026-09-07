//! `main` prologue — register every user-visible throwable class
//! with the runtime exception-class table before the user's body
//! runs.
//!
//! Codegen emits one call to `axle_register_exception_class(name_ptr,
//! class_id)` per exception carrier sema recorded in `HirProgram.types`,
//! enumerated by [`read::class::exception_registrations`]. The runtime
//! stashes the pair in a name→id `HashMap` that `axle_native_throw`
//! (called by `axle_stdlib::native::marshal::raise`) consults when
//! a native FFI function needs to surface an error as a catchable
//! Axle exception.
//!
//! Plain classes (`Console`, `Math`, `Random`, `System`,
//! `ProcessBuilder`, …) carry no `throw`-able payload, so their entries
//! in the registry would never be queried. Sema separates them by
//! carrier — an exception declaration lowers to `HirTypeDef::Exception` —
//! which skips ~30 dead registrations per program (the prelude pulls in
//! the full exception hierarchy plus the system facades).
//!
//! The prologue belongs to the program entry point, identified by
//! `HirFunction::is_program_entry`. Every other function stays untouched,
//! so the cost is paid exactly once per program invocation.

use crate::error::CodegenError;
use crate::hir_codegen::expr::leaves::string_literal::intern_cstring;
use crate::hir_codegen::read;
use crate::hir_codegen::runtime::call_builder::{RuntimeCall, RuntimeReturn};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_common::abi::symbol;
use inkwell::values::BasicMetadataValueEnum;

/// Emit `__axle_simd_init()` at the very top of `main` so the SIMD
/// dispatch table picks the best multi-versioned kernel for the host
/// CPU before any user statement (and therefore any
/// `__axle_simd_fma_*` / `__axle_simd_reduce_*` call) executes. The
/// runtime symbol is `extern "C" fn() -> void`; declared lazily.
pub(in crate::hir_codegen) fn emit_simd_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, symbol::SIMD_INIT, RuntimeReturn::Void).build(labels::LL_CALL)?;
    Ok(())
}

/// Emit `axle_register_exception_class(name_ptr, class_id)` once per
/// class in the program. Called from `emit_body` at the top of
/// `main`, before any user statement runs.
pub(in crate::hir_codegen) fn emit_class_registry<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    // Snapshot (id, name) pairs to drop the immutable borrow on `cg`
    // before any of the per-class emission re-borrows it mutably.
    let pairs = read::class::exception_registrations(cg);

    let i32_ty = cg.context.i32_type();
    for (class_id, name) in pairs {
        let name_ptr = intern_cstring(cg, &name, labels::LL_CSTR)?;
        let id_const = cg.ir().const_exact(i32_ty, i128::from(class_id))?;
        RuntimeCall::new(cg, symbol::REGISTER_EXCEPTION_CLASS, RuntimeReturn::Void)
            .arg_ptr(name_ptr)
            .arg(
                BasicMetadataValueEnum::IntValue(id_const),
                inkwell::types::BasicMetadataTypeEnum::IntType(i32_ty),
            )
            .build(labels::LL_CALL)?;
    }
    Ok(())
}

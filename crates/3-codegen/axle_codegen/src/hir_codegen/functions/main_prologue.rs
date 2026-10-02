//! `main` prologue — register every user-visible throwable class
//! with the runtime exception-class table before the user's body
//! runs.
//!
//! Codegen emits one call to `axle_register_exception_class(name_ptr,
//! class_id)` per exception carrier sema recorded in `HirProgram.types`,
//! enumerated by [`read::class::exception_registrations`]. The runtime
//! stashes the pair in a name→id `HashMap` that `axle_native_throw`
//! (called by `axle_runtime::marshal::raise`) consults when
//! a native FFI function needs to surface an error as a catchable
//! Axle exception.
//!
//! Plain classes (`Console`, `Math`, `Random`, `System`,
//! `ProcessBuilder`, …) carry no `throw`-able payload, so their entries
//! in the registry would never be queried. Sema separates them by
//! carrier — an exception declaration lowers to `HirTypeDef::Exception` —
//! so the prologue registers only what a `throw` can name, and the prelude's
//! system facades cost nothing.
//!
//! This enumerates what the program **holds**, not what it can throw. An
//! exception the compiler raises on its own behalf is in neither until its
//! lowering materialises the class — `Future.timeout(ms)` does, since no Axle
//! signature declares the deadline it enforces. Unregistered, a throw carries
//! no id and matches no `catch`, `catch e : Exception` included.
//!
//! The prologue belongs to the program entry point, identified by
//! `HirFunction::is_program_entry`. Every other function stays untouched,
//! so the cost is paid exactly once per program invocation.

use axle_common::abi::symbol;
use axle_common::IntBits;

use crate::error::CodegenError;
use crate::hir_codegen::expr::leaves::string_literal::intern_cstring;
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

/// Emit `__axle_simd_init()` at the very top of `main` so the SIMD
/// dispatch table picks the best multi-versioned kernel for the host
/// CPU before any user statement (and therefore any
/// `__axle_simd_fma_*` / `__axle_simd_reduce_*` call) executes. The
/// runtime symbol is `extern "C" fn() -> void`; declared lazily.
pub(in crate::hir_codegen) fn emit_simd_init(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, symbol::SIMD_INIT).build(labels::LL_CALL)?;
    Ok(())
}

/// Emit `axle_register_exception_class(name_ptr, class_id)` once per
/// class in the program. Called from `emit_body` at the top of
/// `main`, before any user statement runs.
pub(in crate::hir_codegen) fn emit_class_registry(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    // Snapshot (id, name) pairs to drop the immutable borrow on `cg`
    // before any of the per-class emission re-borrows it mutably.
    let pairs = read::class::exception_registrations(cg);

    let i32_ty = cg.types().int(IntBits::B32);
    for (class_id, name) in pairs {
        let name_ptr = intern_cstring(cg, &name, labels::LL_CSTR)?;
        let id_const = cg.ir().const_exact(i32_ty, i128::from(class_id))?;
        RuntimeCall::new(cg, symbol::REGISTER_EXCEPTION_CLASS)
            .arg(name_ptr.as_c_arg())
            .arg(id_const)
            .build(labels::LL_CALL)?;
    }
    Ok(())
}

//! `main` prologue: registers every user-visible throwable class with the
//! runtime exception-class table before the user's body runs.
//!
//! The exception carriers sema recorded in `HirProgram.types`, enumerated by
//! [`read::class::exception_registrations`], become one `.rodata` array of
//! `(name_ptr, class_id)` rows handed to the runtime in a single
//! `axle_register_exception_classes` call. The runtime stashes the pairs in a
//! name→id `HashMap` that `axle_native_throw` (called by
//! `axle_runtime::marshal::raise`) consults when a native FFI function surfaces
//! an error as a catchable Axle exception. The rows are compile-time constants,
//! so a call per class would buy nothing but a registry write lock and a string
//! global apiece.
//!
//! Plain classes (`Console`, `Math`, `System`, …) carry no `throw`-able
//! payload; an exception declaration lowers to `HirTypeDef::Exception`, so the
//! prologue registers only what a `throw` can name.
//!
//! This enumerates what the program **holds**, not what it can throw. An
//! exception the compiler raises on its own behalf is registered only once its
//! lowering materialises the class (`t.timeout(ms)` does, since no Axle
//! signature declares the deadline it enforces). Unregistered, a throw carries
//! no id and matches no `catch`, `catch e : Exception` included.
//!
//! Only the program entry point (`HirFunction::is_program_entry`) emits the
//! prologue, so the cost is paid once per program invocation.

use axle_common::abi::{symbol, EXCEPTION_CLASS_ID_KIND};
use axle_common::IntBits;

use axle_codegen_llvm_kernel::module;
use axle_codegen_llvm_kernel::types::Packing;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::leaves::string_literal::intern_cstring;
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

/// Emits `__axle_simd_init()` at the top of `main` so the SIMD dispatch table
/// picks the best multi-versioned kernel for the host CPU before any
/// `__axle_simd_*` call executes.
pub(in crate::hir_codegen) fn emit_simd_init(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, symbol::SIMD_INIT).build(labels::LL_CALL)?;
    Ok(())
}

/// Emits the `(name_ptr, class_id)` rows of the program's exception classes as
/// one `.rodata` array and hands the runtime the whole table in a single
/// `axle_register_exception_classes` call. Called from `emit_body` at the top of
/// `main`.
pub(in crate::hir_codegen) fn emit_class_registry(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    // Snapshot (id, name) pairs to drop the immutable borrow on `cg`
    // before any of the per-class emission re-borrows it mutably.
    let pairs = read::class::exception_registrations(cg);
    if pairs.is_empty() {
        return Ok(());
    }

    let class_id_ty = cg.types().int_of(EXCEPTION_CLASS_ID_KIND);
    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();

    let mut rows: Vec<_> = Vec::with_capacity(pairs.len());
    for (class_id, name) in &pairs {
        let name_ptr = intern_cstring(cg, name, labels::LL_CSTR)?;
        let id_const = cg.ir().const_exact(class_id_ty, i128::from(*class_id))?;
        rows.push(
            cg.types()
                .const_struct(&[name_ptr.as_c_arg(), id_const.into()], Packing::Padded)
                .into(),
        );
    }
    let row_ty = cg
        .types()
        .struct_of(&[ptr_ty.into(), class_id_ty.into()], Packing::Padded);
    let init = cg
        .types()
        .const_array(row_ty.into(), &rows)
        .ok_or_else(|| internal_err(msg::EXCEPTION_CLASS_TABLE_NOT_CONSTANT))?;
    let table = module::define_content_addressed(
        &cg.mcg.module,
        labels::LL_EXCEPTION_CLASS_TABLE,
        init.into(),
    );
    let count = cg.ir().const_exact(i64_ty, pairs.len() as i128)?;
    RuntimeCall::new(cg, symbol::REGISTER_EXCEPTION_CLASSES)
        .arg(table.address())
        .arg(count)
        .build(labels::LL_CALL)?;
    Ok(())
}

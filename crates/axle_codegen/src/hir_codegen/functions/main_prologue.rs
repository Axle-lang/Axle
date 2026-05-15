//! `main` prologue — register every user-visible class with the
//! runtime exception-class table before the user's body runs.
//!
//! Codegen emits one call to `axle_register_exception_class(name_ptr,
//! class_id)` per `HirTypeDef::Class` in `HirProgram.types`. The
//! runtime stashes the pair in a name→id `HashMap` that
//! `axle_native_throw` (called by `axle_stdlib::native::marshal::raise`)
//! consults when a native FFI function needs to surface an error as
//! a catchable Axle exception.
//!
//! Why every class instead of only `Throwable` subclasses: walking
//! the base chain to filter would force codegen to depend on
//! sema's class-hierarchy walker, which we'd rather keep out of the
//! emitter. The registry lookup is O(1) and an unused entry costs
//! a `String` + a `u32` — negligible next to the rest of the
//! per-program LLVM module. The runtime simply never queries the
//! non-exception names.
//!
//! The prologue is emitted only when `f.name == "main"`. Other
//! functions stay untouched so the cost is paid exactly once per
//! program invocation.

use super::super::expr::leaves::string_literal::intern_cstring;
use super::super::runtime::call_builder::{RuntimeCall, RuntimeReturn};
use super::super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::HirTypeDef;
use inkwell::values::BasicMetadataValueEnum;

/// Emit `axle_register_exception_class(name_ptr, class_id)` once per
/// class in the program. Called from `emit_body` at the top of
/// `main`, before any user statement runs.
pub(in crate::hir_codegen) fn emit_class_registry<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    // Snapshot (id, name) pairs to drop the immutable borrow on `cg`
    // before any of the per-class emission re-borrows it mutably.
    let pairs: Vec<(u32, String)> = cg
        .hir
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Class { name, .. } => Some((id.0, name.clone())),
            _ => None,
        })
        .collect();

    let i32_ty = cg.context.i32_type();
    for (class_id, name) in pairs {
        let name_ptr = intern_cstring(cg, &name, labels::LL_CSTR)?;
        let id_const = i32_ty.const_int(class_id as u64, false);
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

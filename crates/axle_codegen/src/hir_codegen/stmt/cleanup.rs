//! Scope-exit cleanup statement lowerings.
//!
//! The compiler-inserted teardown statements `drop_insertion` stamps on
//! the HIR (`StringFree`, `MutexDestroy`, `StackDtor`) lower to a single
//! runtime call / destructor invocation each. They live here, beside the
//! `dispatcher`, so the dispatcher stays a pure router (the `free_stmt` /
//! `array_free` siblings already own `Free` / `FreeArray` / `DropArray` /
//! `DropOwnedObject`). Each `lower_*` handler returns `Result<(), …>`
//! (the dispatcher-handler exception to the `lower_`/`emit_` naming rule).

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::runtime_call::{RuntimeCall, RuntimeReturn};
use crate::hir_codegen::ProgramCodegen;

/// `HirStmtKind::StringFree(e)` lowering — emit `axle_string_free(ptr)`
/// on the buffer behind an owned `AxleString` binding.
pub(in crate::hir_codegen) fn lower_string_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &axle_hir::HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let ptr = v.expect_pointer("string_free")?;
    RuntimeCall::new(
        cg,
        axle_common::abi::symbol::STRING_FREE,
        RuntimeReturn::Void,
    )
    .arg_ptr(ptr)
    .build(crate::labels::LL_FFI_STR_FREE_CALL)?;
    Ok(())
}

/// `HirStmtKind::MutexDestroy(e)` lowering — emit
/// `axle_mutex_destroy(lock_ptr)` so the runtime registry releases its
/// per-key entry at the owning scope-exit.
pub(in crate::hir_codegen) fn lower_mutex_destroy<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &axle_hir::HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let ptr = v.expect_pointer("mutex_destroy")?;
    RuntimeCall::new(
        cg,
        axle_common::abi::symbol::MUTEX_DESTROY,
        RuntimeReturn::Void,
    )
    .arg_ptr(ptr)
    .build(crate::labels::LL_SYNC_CALL)?;
    Ok(())
}

/// `HirStmtKind::StackDtor { class, ptr }` lowering — call the user
/// destructor `<class>::__dtor(ptr)` at frame pop. No `free` follows :
/// the alloca is reclaimed by the LLVM frame.
pub(in crate::hir_codegen) fn lower_stack_dtor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: axle_hir::TypeId,
    ptr: &axle_hir::HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr)?;
    let ptr_val = v.expect_pointer("stack_dtor")?;
    let Some(&dtor_fid) = cg.indices.destructors.get(&class) else {
        return Err(internal_err(msg::stack_dtor_no_destructor(class)));
    };
    let dtor_fn = cg.resolve_function(dtor_fid)?;
    cg.mcg.builder.build_call(
        dtor_fn,
        &[ptr_val.into()],
        crate::labels::LL_REFCOUNT_DTOR_CALL,
    )?;
    Ok(())
}

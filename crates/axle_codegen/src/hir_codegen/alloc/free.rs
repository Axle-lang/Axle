//! `free(expr)` statement — manual heap deallocation via the libc
//! `free` FFI symbol.

use super::array_free;
use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::labels;
use axle_common::abi::fn_name;
use axle_hir::{HirExpr, TypeId};

/// `free(expr)` — emit the libc `free(ptr)` FFI call. Sema is
/// responsible for rejecting non-pointer operands.
///
/// A dynamic array (`T[]`, `HirType::Array { size: Dynamic, .. }`)
/// carries the `[ capacity | length ]` header written by
/// `malloc<T>(n)`, so the address libc must release is the header
/// base, not the user-visible element-0 pointer. Every other freeable
/// operand (`HeapOwned<T>`, raw `ptr<T>`, …) has no such prefix and is
/// freed as-is.
pub(in crate::hir_codegen) fn lower_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let arg = v.expect_pointer("free")?;
    let arg = if operand.ty.is_dynamic_array() {
        crate::hir_codegen::mem::dynamic_array_alloc_base(cg, arg)?
    } else {
        arg
    };
    let sym = cg.abi().resolve_runtime(fn_name::FREE)?;
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(arg)
        .build(labels::LL_FREE_CALL)?;
    Ok(())
}

/// `DropOwnedObject { class_id, ptr, nullable }` — compiler-inserted
/// scope-exit teardown of a heap `HeapOwned<T>` object: optional
/// `<class>::__dtor(ptr)` then `libc::free(ptr)` at the raw libc
/// allocation (no `[capacity|length]` header, unlike `FreeArray`).
///
/// When `nullable` the operand is a `Nullable<HeapOwned<T>>` (e.g. the
/// value `Shared::try_unwrap` recovers): the dtor+free run under a
/// `ptr != null` guard, so a `None` result is a no-op.
pub(in crate::hir_codegen) fn lower_drop_owned_object<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_id: Option<TypeId>,
    ptr_expr: &HirExpr,
    nullable: bool,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr_expr)?;
    let ptr = v.expect_pointer("drop_owned_object")?;
    if !nullable {
        return array_free::emit_dtor_then_free(cg, class_id, ptr);
    }
    // `if ptr != null { dtor; free; }` — `None` (null) frees nothing.
    let function = cg.current_function()?;
    let do_bb = cg
        .context
        .append_basic_block(function, labels::LL_DROP_OWNED_DO_BB);
    let end_bb = cg
        .context
        .append_basic_block(function, labels::LL_DROP_OWNED_END_BB);
    let is_null = cg
        .mcg
        .builder
        .build_is_null(ptr, labels::LL_DROP_OWNED_IS_NULL)?;
    cg.mcg
        .builder
        .build_conditional_branch(is_null, end_bb, do_bb)?;
    cg.mcg.builder.position_at_end(do_bb);
    array_free::emit_dtor_then_free(cg, class_id, ptr)?;
    cg.mcg.builder.build_unconditional_branch(end_bb)?;
    cg.mcg.builder.position_at_end(end_bb);
    Ok(())
}

/// `DropArray { ptr, has_header, free_size }` — tier-correct scope-exit
/// free of a heap array buffer local (`T[N](v)` / `malloc<T>(n)` that
/// would otherwise leak). The libc base is `ptr - ARRAY_HEADER_SIZE`
/// when `has_header` (the `[capacity|length]` prefix of `malloc<T>(n)`),
/// else `ptr` (`T[N](v)` carries no header). `free_size = Some(n)` is
/// the mmap'd huge tier → `__axle_runtime_huge_free(base, n)` (munmap
/// the exact original size); `None` is the libc tier → `libc::free`.
pub(in crate::hir_codegen) fn lower_drop_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr_expr: &HirExpr,
    has_header: bool,
    free_size: Option<u64>,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr_expr)?;
    let arr_ptr = v.expect_pointer("drop_array")?;
    let base = if has_header {
        crate::hir_codegen::mem::dynamic_array_alloc_base(cg, arr_ptr)?
    } else {
        arr_ptr
    };
    match free_size {
        Some(n) => {
            let sym = cg.abi().resolve_runtime(fn_name::HUGE_FREE)?;
            let size = cg.context.i64_type().const_int(n, false);
            RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
                .arg_ptr(base)
                .arg_int(size)
                .build(labels::LL_HUGE_FREE_CALL)?;
        }
        None => {
            let sym = cg.abi().resolve_runtime(fn_name::FREE)?;
            RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
                .arg_ptr(base)
                .build(labels::LL_FREE_CALL)?;
        }
    }
    Ok(())
}

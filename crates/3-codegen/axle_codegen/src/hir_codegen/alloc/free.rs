//! `free(expr)` statement — manual heap deallocation via the libc
//! `free` FFI symbol.

use super::array_free;
use super::tier_resolver::emit_buffer_free;
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::read;
use crate::labels;
use axle_hir::{HirExpr, TypeId};

/// `free(expr)` — emit the libc `free(ptr)` FFI call. Sema is
/// responsible for rejecting non-pointer operands.
///
/// A value **typed** `T[]` (`HirType::Array { size: Dynamic, .. }`) is by
/// definition the data pointer of a `[ capacity | length | data… ]` buffer,
/// so the address libc must release is the header base. That is the type's
/// own meaning, not a proxy for it: a static `T[N]` is a distinct type
/// precisely because it carries no header.
///
/// A `malloc<T>(n)` **binding** does not reach here at all. `promote_array_size`
/// types it `HeapOwned<T>` — the same spelling as a single object — so nothing
/// in the operand distinguishes the two, and reading the header-ness off it
/// released the payload address on every such free. `drop_insertion` rewrites
/// those to `DropArray`, carrying the header offset and the tier's own
/// deallocator from the plan the declaration classified. Every remaining
/// operand (a `HeapOwned<T>` object, a raw `ptr<T>`) has no prefix and is
/// freed as-is.
pub(in crate::hir_codegen) fn lower_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    // A field whose child lives **inside** its parent has no allocation of its
    // own: the sub-object goes away with the parent, and there is no pointer
    // left to release. This is the one release `field_inline` deletes — the
    // synthesised destructor's `free(self.f)`, which its gate exempts precisely
    // because it is the operation the fold removes. Lowering it would hand the
    // allocator an interior pointer.
    if read::place::inlined_field(cg, operand).is_some() {
        return Ok(());
    }
    let v = cg.lower_expr(operand)?;
    let arg = v.expect_pointer("free")?;
    let arg = if operand.ty.is_dynamic_array() {
        crate::hir_codegen::mem::dynamic_array_alloc_base(cg, arg)?
    } else {
        arg
    };
    // A user `free(expr)` carries no huge-tier size stamp — sema keeps
    // huge owning-arrays on `DropArray` — so it releases the libc tier.
    emit_buffer_free(cg, arg, None)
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
    // A child folded into its parent has no allocation of its own — the same
    // deletion `lower_free` performs, on the other shape the synthesised
    // destructor's field release takes. It is not an optimisation here: the
    // operand is an interior pointer into the parent's block, and handing it
    // to an allocator is a corruption, so the release must be skipped on both
    // paths or on neither.
    if read::place::inlined_field(cg, ptr_expr).is_some() {
        return Ok(());
    }
    let v = cg.lower_expr(ptr_expr)?;
    let ptr = v.expect_pointer("drop_owned_object")?;
    if !nullable {
        return array_free::emit_dtor_then_free(cg, class_id, ptr);
    }
    // `if ptr != null { dtor; free; }` — `None` (null) frees nothing.
    let function = cg.current_function()?;
    let do_bb = cg.ir().append_in(function, labels::LL_DROP_OWNED_DO_BB);
    let end_bb = cg.ir().append_in(function, labels::LL_DROP_OWNED_END_BB);
    let is_null = cg.ir().is_null(ptr, labels::LL_DROP_OWNED_IS_NULL)?;
    cg.ir().cond_br(is_null, end_bb, do_bb)?;
    cg.ir().position(do_bb);
    array_free::emit_dtor_then_free(cg, class_id, ptr)?;
    cg.ir().br(end_bb)?;
    cg.ir().position(end_bb);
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
    emit_buffer_free(cg, base, free_size)
}

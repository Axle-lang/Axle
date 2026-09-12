//! `free(expr)` statement — manual heap deallocation via the libc
//! `free` FFI symbol.

use axle_hir::{HirExpr, TypeId};

use axle_codegen_kernel::regions::{NullGuard, NullGuardLabels};

use super::tier_resolver::emit_buffer_free;
use super::{array_free, ProgramCodegen};
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::mem::dynamic_array_alloc_base;
use crate::hir_codegen::read;
use crate::labels;

/// `free(expr)` — emit the libc `free(ptr)` FFI call. Sema is
/// responsible for rejecting non-pointer operands.
///
/// A value **typed** `T[]` (`HirType::Array { size: Dynamic, .. }`) is by
/// definition the data pointer of a `[ capacity | length | data… ]` buffer,
/// so the address the allocator must release is the header base. That is the
/// type's own meaning, not a proxy for it: a static `T[N]` is a distinct type
/// precisely because it carries no header.
///
/// Such an operand is released through the same
/// [`array_free::free_dynamic_array_buffer`] the scope-exit `FreeArray` uses,
/// because the tier is not knowable here: a `T[]` binding or field may hold
/// either a libc buffer or an mmap'd huge one, depending on the size of the
/// value last stored. That helper recovers the exact original byte size from
/// the capacity header and hands it to `__axle_runtime_huge_free`, which
/// `munmap`s a huge buffer and `libc::free`s a small one. Releasing it as a
/// plain libc buffer would `free` an mmap'd region whenever the author wrote
/// the release the compiler would otherwise have inserted.
///
/// A headerless buffer (`T[N](v)`, typed `HeapOwned<T>`) does not reach here:
/// `drop_insertion` rewrites its free to `DropArray`, carrying the header
/// offset and the tier's deallocator from the plan the declaration classified,
/// because nothing in that operand's type distinguishes it from a single
/// object. Every remaining operand (a `HeapOwned<T>` object, a raw `ptr<T>`)
/// has no prefix and is freed as-is.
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
    if operand.ty.is_dynamic_array() {
        // Guarded, like `FreeArray` and `DropOwnedObject`. The libc branch
        // below needs no guard because `libc::free(NULL)` is a no-op; this
        // one does, because it first walks back 16 bytes to the header and
        // the huge tier reads the capacity out of it to size the `munmap`.
        // A null buffer reaches here whenever a release already ran and
        // cleared the slot — which is exactly what the clearing is for.
        let guard = NullGuard::open(&cg.ir(), arg, array_free::null_guard_labels())?;
        let base = dynamic_array_alloc_base(cg, arg)?;
        array_free::free_dynamic_array_buffer(cg, &operand.ty, base)?;
        guard.close(&cg.ir())?;
        return Ok(());
    }
    // No header, and no tier to recover one from: a raw pointer or a single
    // owned object is the libc allocation itself.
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
    let guard = NullGuard::open(
        &cg.ir(),
        ptr,
        NullGuardLabels {
            compare: labels::LL_DROP_OWNED_IS_NULL,
            work: labels::LL_DROP_OWNED_DO_BB,
            join: labels::LL_DROP_OWNED_END_BB,
        },
    )?;
    array_free::emit_dtor_then_free(cg, class_id, ptr)?;
    guard.close(&cg.ir())?;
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
    // Null guard, as `DropOwnedObject` above and `FreeArray` both carry.
    // A null buffer is reachable — a field whose release already ran and
    // cleared the slot, a never-set array field zeroed by `zero_init` — and
    // neither step below tolerates it: `has_header` computes `ptr - 16`, and
    // the huge tier reads the capacity out of that header to size the
    // `munmap`. `libc::free(NULL)` being a no-op does not save either one,
    // which is why the guard is on the whole release and not on the call.
    //
    // This is the half of the slot-clearing contract that lives on the
    // reader's side: `explicit_free` clears a field it releases so nothing
    // releases it twice, and that only holds while every release skips a
    // cleared slot.
    let guard = NullGuard::open(&cg.ir(), arr_ptr, array_free::null_guard_labels())?;
    let base = if has_header {
        dynamic_array_alloc_base(cg, arr_ptr)?
    } else {
        arr_ptr
    };
    emit_buffer_free(cg, base, free_size)?;
    guard.close(&cg.ir())?;
    Ok(())
}

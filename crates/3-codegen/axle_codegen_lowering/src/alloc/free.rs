//! `drop expr` statement — manual heap deallocation via the libc
//! `free` FFI symbol.

use axle_hir_core::ids::TypeId;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::ir::Pointer;
use axle_codegen_llvm_kernel::regions::{NullGuard, NullGuardLabels};

use super::array_free::{self, FreeDoor};
use super::refcount::PointerNullability;
use super::tier_resolver::emit_buffer_free;
use super::trait_drop;
use crate::ctx::llvm_helpers::ExpectPointer;
use crate::error::CodegenError;
use crate::labels;
use crate::mem::dynamic_array_alloc_base;
use crate::{read, ProgramCodegen};

/// A hand-written `drop expr`; sema rejects non-pointer operands.
///
/// A value typed `T[]` (`HirType::Array { size: Dynamic, .. }`) is the data
/// pointer of a `[ capacity | length | data… ]` buffer, so the address to
/// release is the header base (a static `T[N]` has no header). It goes through
/// [`array_free::free_dynamic_array_buffer`], the same door as the scope-exit
/// `FreeArray`, because the tier is not knowable here: the binding may hold a
/// libc buffer or an mmap'd huge one, and releasing the latter as libc would
/// free an mmap'd region.
///
/// A headerless buffer (`T[N](v)`, typed `HeapOwned<T>`) does not reach here:
/// `drop_insertion` rewrites its free to `DropArray`, since nothing in that
/// operand's type distinguishes it from a single object. Every remaining
/// operand (a `HeapOwned<T>` object, a raw `ptr<T>`) has no prefix and is freed
/// as-is.
pub(crate) fn lower_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    read::place::refuse_inlined_release(cg, operand)?;
    let v = cg.lower_expr(operand)?;
    let arg = v.expect_pointer("free")?;
    if operand.ty.is_dynamic_array() {
        // Guarded, unlike the libc branch (`free(NULL)` is a no-op): this one
        // walks back to the header. A release that cleared the slot leaves null.
        let guard = NullGuard::open(&cg.ir(), arg, array_free::null_guard_labels())?;
        let base = dynamic_array_alloc_base(cg, arg)?;
        array_free::free_dynamic_array_buffer(cg, &operand.ty, base)?;
        guard.close(&cg.ir())?;
        return Ok(());
    }

    // A raw pointer or a single owned object is the libc allocation itself.
    emit_buffer_free(cg, arg, None)
}

/// `DropOwnedObject { class_id, ptr, nullable }`: the compiler-inserted
/// scope-exit teardown of a `HeapOwned<T>` object, its destructor (if any) then
/// `libc::free` of the object itself (no array header).
///
/// When `nullability` is `MaybeNull` the operand is a `Nullable<HeapOwned<T>>`
/// (e.g. what `unshare` recovers) and the teardown runs under a `ptr != null`
/// guard.
pub(crate) fn lower_drop_owned_object<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_id: Option<TypeId>,
    ptr_expr: &HirExpr,
    nullability: PointerNullability,
) -> Result<(), CodegenError> {
    read::place::refuse_inlined_release(cg, ptr_expr)?;
    let v = cg.lower_expr(ptr_expr)?;
    let ptr = v.expect_pointer("drop_owned_object")?;
    if !nullability.emits_null_guard() {
        return array_free::emit_dtor_then_free(cg, class_id, ptr, FreeDoor::Frame);
    }
    let guard = NullGuard::open(
        &cg.ir(),
        ptr,
        NullGuardLabels {
            compare: labels::LL_DROP_OWNED_IS_NULL,
            work: labels::LL_DROP_OWNED_DO_BB,
            join: labels::LL_DROP_OWNED_END_BB,
        },
    )?;
    array_free::emit_dtor_then_free(cg, class_id, ptr, FreeDoor::Frame)?;
    guard.close(&cg.ir())?;
    Ok(())
}

/// `DropTraitObject { trait_id, ptr, nullable }`: the scope-exit teardown of a
/// trait-typed owned value. The concrete class is a run-time fact, so the
/// release is the tag dispatch in [`super::trait_drop`]; a `MaybeNull` operand
/// (the `Nullable<Trait>` spelling) runs it under a null guard.
pub(crate) fn lower_drop_trait_object<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    trait_id: TypeId,
    ptr_expr: &HirExpr,
    nullability: PointerNullability,
) -> Result<(), CodegenError> {
    read::place::refuse_inlined_release(cg, ptr_expr)?;
    let v = cg.lower_expr(ptr_expr)?;
    let ptr = v.expect_pointer("drop_trait_object")?;
    // Every release site is a call to the trait's shared function; the one
    // statement left is that function's own body, whose switch this lowers.
    let is_dispatcher = cg
        .current_fn()
        .is_some_and(read::function::is_trait_release_dispatcher);
    if is_dispatcher {
        return trait_drop::emit_switch(cg, trait_id, ptr, nullability);
    }
    trait_drop::release(cg, trait_id, ptr, nullability)
}

/// Whether a heap array buffer is preceded by the `[ capacity | length ]` header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArrayHeader {
    /// `T[N](v)`: the pointer is the allocation base.
    Absent,
    /// `new T[n]`: the allocation base is `ptr - ARRAY_HEADER_SIZE`.
    Present,
}

impl ArrayHeader {
    /// Reads the header stamp a `DropArray` carries.
    pub(crate) fn from_stamp(has_header: bool) -> Self {
        match has_header {
            true => Self::Present,
            false => Self::Absent,
        }
    }
}

/// `DropArray { ptr, has_header, free_size }`: the scope-exit release of a heap
/// array buffer local (`T[N](v)` or `new T[n]`). The allocation base is
/// `ptr - ARRAY_HEADER_SIZE` when the buffer has a header (`new T[n]`), else
/// `ptr`.
///
/// `free_size = Some(n)` is the mmap'd huge tier
/// (`__axle_runtime_huge_free(base, n)`); `None` is the libc tier.
pub(crate) fn lower_drop_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr_expr: &HirExpr,
    header: ArrayHeader,
    free_size: Option<u64>,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr_expr)?;
    let arr_ptr = v.expect_pointer("drop_array")?;
    lower_drop_array_ptr(cg, arr_ptr, header, free_size)
}

/// [`lower_drop_array`] over an already-materialised buffer pointer, the form a
/// coroutine frame slot's release takes (the pointer is a parameter, with no HIR
/// expression to lower).
pub(crate) fn lower_drop_array_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: Pointer<'ctx>,
    header: ArrayHeader,
    free_size: Option<u64>,
) -> Result<(), CodegenError> {
    // A null buffer is reachable (a released field cleared its slot, a never-set
    // array field is zeroed) and neither the header offset nor the huge tier's
    // capacity read tolerates it. This is the reader's half of the
    // slot-clearing contract: `explicit_free` clears a field it releases, which
    // only prevents a double release while every release skips a cleared slot.
    let guard = NullGuard::open(&cg.ir(), arr_ptr, array_free::null_guard_labels())?;
    let base = match header {
        ArrayHeader::Present => dynamic_array_alloc_base(cg, arr_ptr)?,
        ArrayHeader::Absent => arr_ptr,
    };
    emit_buffer_free(cg, base, free_size)?;
    guard.close(&cg.ir())?;
    Ok(())
}

#[cfg(test)]
#[path = "free_tests.rs"]
mod tests;

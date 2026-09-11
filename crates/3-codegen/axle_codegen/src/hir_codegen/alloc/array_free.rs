//! `HirStmtKind::FreeArray` lowering — release a dynamic-array
//! buffer with an optional per-element cleanup walk.
//!
//! The variant tag on `ArrayElementCleanup` selects the per-slot
//! shape :
//!
//! * `None` — POD element type. Collapses to a single
//!   `libc::free(ptr)` (same as [`super::free::lower_free`]).
//! * `RefcountDec(class)` — `Shared<U>` element. Codegen emits
//!   `axle_refcount_decrement(slot)` on every non-null slot ; on the
//!   strong count's `== 1` branch it calls U's destructor (when `class`
//!   is `Some` — U has one registered) and then `axle_shared_free(slot)`
//!   before the buffer is freed. `axle_shared_free` only releases the
//!   block, so the dtor call is the compiler's responsibility here.
//! * `DtorThenFree(class)` — user class with a `drop()` destructor. Codegen
//!   emits `<class>::__dtor(slot) + libc::free(slot)` on every
//!   non-null slot before the buffer is freed.
//! * `FreeString` — owned `string` element (a collection's stamped backing
//!   field). Codegen emits `axle_string_free(slot)` on every non-null slot
//!   before the buffer is freed — no dtor branch (a `string` carries no
//!   destructor). The call is safe on a literal (the runtime no-ops on the
//!   static length-tag) and on an unwritten capacity slot (zeroed → null →
//!   skipped by the walk).
//! * `WeakDec` — non-owning `Weak<U>` element. Codegen emits
//!   `axle_weak_decrement(slot)` on every non-null slot before the buffer is
//!   freed — never a strong dtor/free, so the `U` a live strong owner still
//!   holds is left untouched (releasing it here would double-free it).
//!
//! The walk reads the dynamic-array length from the `i64`
//! immediately above the user-visible pointer — the array layout
//! is `[ i64 capacity | i64 length ] [ T x capacity ]`.

use inkwell::values::PointerValue;

use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::ElemGep;
use axle_codegen_kernel::regions::{CountedLoop, CountedLoopLabels, NullGuard, NullGuardLabels};
use axle_common::abi::fn_name;
use axle_common::limits::{ARRAY_HEADER_KIND, ARRAY_HEADER_SIZE};
use axle_hir::{ArrayElementCleanup, HirExpr, HirType};

use super::refcount::{self, PointerNullability};
use super::runtime_call::RuntimeCall;
use super::tier_resolver::emit_buffer_free;
use super::{dtor, transitions, ProgramCodegen};
use crate::abi_resolver::runtime_symbol;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::mem::ObjectHeaders;
use crate::hir_codegen::mem::{array_total_bytes, dynamic_array_alloc_base, ArraySize, CountBound};
use crate::labels;

/// `FreeArray` lowering from a HIR expression that evaluates to the array
/// pointer (the `HirStmtKind::FreeArray` scope-exit / field-teardown site).
/// Lowers the expression to its pointer and delegates to
/// [`lower_free_array_ptr`], which owns the per-slot walk and the
/// tier-correct buffer free.
pub(in crate::hir_codegen) fn lower_free_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr_expr: &HirExpr,
    element_cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr_expr)?;
    let arr_ptr = v.expect_pointer("free_array")?;
    lower_free_array_ptr(cg, arr_ptr, &ptr_expr.ty, element_cleanup)
}

/// `FreeArray` lowering from an already-materialised array pointer plus the
/// array's static `HirType` (an `Array { elem, .. }`). The `element_cleanup`
/// tag drives the per-slot release shape ; the trailing tier-correct buffer
/// free is always emitted. Split out from [`lower_free_array`] so a caller
/// holding the raw union pointer of a `T[]` enum payload
/// (`stmt::drop_enum`) can reuse the exact per-element walk without an HIR
/// expression to lower — the pointer is loaded straight out of the variant's
/// storage slot.
pub(in crate::hir_codegen) fn lower_free_array_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: PointerValue<'ctx>,
    arr_ty: &HirType,
    element_cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    // Null guard: the element walk reads the length header and the base free
    // computes `arr_ptr - 16` — both are UB on a null buffer. A null slot is
    // reachable (a zero-init'd never-set array field, or a reclaim of an
    // owned-array slot before its first store), so skip the whole teardown
    // when `arr_ptr` is null. `libc::free(NULL)` alone would be a no-op, but
    // the header GEP is not, hence the guard rather than relying on `free`.
    let guard = NullGuard::open(&cg.ir(), arr_ptr, null_guard_labels())?;
    match element_cleanup {
        ArrayElementCleanup::None => {}
        ArrayElementCleanup::RefcountDec(class, atomicity) => {
            let class = *class;
            let atomicity = *atomicity;
            emit_element_walk(cg, arr_ptr, move |cg, slot_ptr| {
                // An unwritten capacity slot is zero-initialised (see the
                // sema `zero_data` contract), so a per-slot element — even
                // one typed as a non-nullable `Shared<U>` — can be null
                // here; the guarded branch always stays on.
                refcount::emit_refcount_dec_with_drop(
                    cg,
                    slot_ptr,
                    class,
                    atomicity,
                    PointerNullability::MaybeNull,
                )
            })?;
        }
        ArrayElementCleanup::DtorThenFree(class) => {
            let class = *class;
            emit_element_walk(cg, arr_ptr, move |cg, slot_ptr| {
                emit_dtor_then_free(cg, Some(class), slot_ptr)
            })?;
        }
        ArrayElementCleanup::FreeString => {
            emit_element_walk(cg, arr_ptr, emit_free_string_slot)?;
        }
        ArrayElementCleanup::WeakDec => {
            // A `Weak<U>` element: release the array's weak reference on every
            // non-null slot (`axle_weak_decrement`, null-safe) — never a strong
            // dtor/free, so the pointed-to `U` a live strong owner still holds
            // is never touched here.
            emit_element_walk(cg, arr_ptr, transitions::emit_weak_dec_slot)?;
        }
    }

    // The user pointer sits past the `[ capacity | length ]` header; the
    // free releases the real base 16 bytes below it. A field/local `T[]`
    // may hold either a libc or an mmap'd huge buffer — a tier known only at
    // runtime — so the free recovers the exact original byte size from the
    // capacity header and routes through the tier-dispatching
    // `huge_free(base, n)` (munmap when huge, libc otherwise).
    let base = dynamic_array_alloc_base(cg, arr_ptr)?;
    free_dynamic_array_buffer(cg, arr_ty, base)?;
    guard.close(&cg.ir())?;
    Ok(())
}

/// The label triple every array-buffer release opens its null guard with.
///
/// One producer, because the three releases that reach the header
/// (`FreeArray`, `DropArray`, the `T[]` branch of `free`) are the same
/// operation seen from three statements, and reading the IR back is how
/// their agreement is checked.
pub(in crate::hir_codegen) fn null_guard_labels() -> NullGuardLabels<'static> {
    NullGuardLabels {
        test: labels::LL_ARR_FREE_GUARD_NULL,
        work: labels::LL_ARR_FREE_WORK_BB,
        join: labels::LL_ARR_FREE_DONE_BB,
    }
}

/// Tier-correct release of a dynamic-array backing buffer whose allocator is
/// only known at runtime (an owned `T[]` field or local may hold either a
/// libc buffer or an mmap'd huge one, depending on the size of the value
/// last stored — a fact no static per-field stamp can carry). Reads the
/// `[capacity|length]` header and recomputes the exact byte size the paired
/// allocation used (`array_total_bytes`, the same formula), then
/// `__axle_runtime_huge_free(base, n)` — which `munmap`s a huge buffer
/// (`n >= HUGE_PAGE_MIN_BYTES`) and `libc::free`s a small one. Falls back to
/// a plain libc free when the element type is not a sized array element
/// (unreachable for a real `FreeArray`, whose subject is always a dynamic
/// `T[]`).
///
/// Shared with [`super::free::lower_free`]: a hand-written `free(arr)` on a
/// dynamic `T[]` releases the same buffer the scope-exit teardown would, so it
/// must recover the same size and route through the same tier dispatcher —
/// handing an mmap'd buffer to `libc::free` because the release was spelled by
/// the author rather than inserted is the mismatch this sharing rules out.
pub(super) fn free_dynamic_array_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ty: &HirType,
    base: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    // Not a `T[]`, or an element type with no LLVM storage mapping: the
    // exact byte size the allocation used cannot be recomputed, so release
    // it as a plain libc buffer rather than guessing a `munmap` length.
    let Some(elem) = arr_ty.array_element() else {
        return emit_buffer_free(cg, base, None);
    };
    if cg.mcg.type_mapper.array_elem_storage_type(elem).is_err() {
        return emit_buffer_free(cg, base, None);
    }
    // The capacity slot *is* the allocation base: `base` is `arr_ptr` less
    // `ARRAY_HEADER_SIZE`, and `limits.rs` pins
    // `ARRAY_HEADER_SIZE == -ARRAY_CAP_OFFSET` with a `const _` assert. Reading
    // it through `base` rather than re-deriving `arr_ptr + ARRAY_CAP_OFFSET`
    // keeps one address under one name — the two GEPs were byte-identical and
    // differed only in their label.
    let cap_ty = cg.ir().int_type_of(ARRAY_HEADER_KIND);
    let cap = downcast::expect_int(
        cg.ir().load(cap_ty, base, labels::LL_ARR_FREE_CAP)?,
        "a dynamic-array header slot holds ARRAY_HEADER_KIND",
    )?;
    let n = array_total_bytes(
        cg,
        ArraySize {
            count: cap,
            elem,
            header: ARRAY_HEADER_SIZE,
            // The teardown has no count *expression* to have proved anything
            // about — but it does not need one. This capacity is in the header
            // because an allocation put it there, and that allocation sized
            // itself with this same `count * sizeof(T) + header`, through this
            // same function, trapping rather than wrapping. Recomputing a total
            // that already fit cannot overflow, so the checked pair here would
            // guard against a value the program cannot hold.
            bound: CountBound::HeaderRoundTrip,
        },
    )?;
    let sym = runtime_symbol(fn_name::HUGE_FREE)?;
    RuntimeCall::new(cg, sym)
        .arg(base)
        .arg(n)
        .build(labels::LL_HUGE_FREE_CALL)?;
    Ok(())
}

/// Per-slot `axle_string_free` for an owned `string` element. The mirror
/// of the per-slot refcount drop without the last-strong / dtor branch: a
/// `string` carries no refcount header and no user destructor, so the slot
/// is released in one call. The walk only reaches this for a non-null slot
/// (its null-skip), and the runtime's `axle_string_free` no-ops on a
/// literal (the static length-tag), so no guard is needed here.
pub(in crate::hir_codegen) fn emit_free_string_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    slot_ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let free_sym = runtime_symbol(fn_name::STRING_FREE)?;
    RuntimeCall::new(cg, free_sym)
        .arg(slot_ptr)
        .build(labels::LL_ARR_FREE_STRING_CALL)?;
    Ok(())
}

/// `<class>::__dtor(ptr)` (when `class` is `Some` and a destructor is
/// registered) then `libc::free(ptr)`. The single dtor-then-free path,
/// shared by the `FreeArray` per-slot walk (always `Some(class)` — only
/// `DtorThenFree` reaches it) and the single-object `DropOwnedObject`
/// teardown ([`super::free::lower_drop_owned_object`], where `class` may
/// be `None` for a destructor-less `HeapOwned<T>`).
///
/// The dtor lookup is silent when the class has none registered — only
/// classes with a dtor reach `DtorThenFree`, so a missing entry would
/// surface elsewhere as a sema/codegen drift.
pub(in crate::hir_codegen) fn emit_dtor_then_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: Option<axle_hir::TypeId>,
    ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    if let Some(class) = class {
        dtor::emit_if_any(cg, class, ptr)?;
    }
    let free_sym = runtime_symbol(fn_name::FREE)?;
    RuntimeCall::new(cg, free_sym)
        .arg(ptr)
        .build(labels::LL_FREE_CALL)?;
    Ok(())
}

/// Emit the per-element cleanup loop : load the array length from
/// the `ARRAY_LEN_OFFSET` header slot, iterate `0..len`, load each
/// slot's pointer, run `body` for every non-null slot.
fn emit_element_walk<'ctx, 'hir, F>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: PointerValue<'ctx>,
    mut body: F,
) -> Result<(), CodegenError>
where
    F: FnMut(&mut ProgramCodegen<'ctx, 'hir>, PointerValue<'ctx>) -> Result<(), CodegenError>,
{
    let i64_ty = cg.context.i64_type();
    let opaque_ptr_ty = cg.opaque_ptr_type();

    // The kernel's length door owns the offset and the SAFETY of the backward
    // GEP, so the free walk, the header write and the bounds guard all reach
    // the slot through one layout table.
    let len_ptr = cg
        .ir()
        .array_len_field(arr_ptr, labels::LL_ARR_FREE_LEN_GEP)?;
    let len_val = cg.ir().load_int_at(len_ptr, labels::LL_ARR_FREE_LEN)?;

    // Entry-block alloca: `emit_element_walk` can run inside a user loop (a
    // dynamic array declared-and-freed each iteration), so a body-positioned
    // counter slot would re-allocate every iteration and overflow the stack.
    // Where a slot lives is codegen's rule, so the slot is made here and the
    // kernel loop is handed it; the loop re-initialises it to 0 on entry.
    let i_slot = cg.entry_slot(i64_ty.into(), labels::LL_ARR_FREE_I_SLOT)?;
    let walk = CountedLoop::open(
        &cg.ir(),
        i_slot,
        len_val,
        // Signed, where every other buffer walk reads its count unsigned: this
        // length comes out of the heap header rather than a register the
        // compiler filled. On a corrupted header a signed compare leaves the
        // loop, while an unsigned one reads the same bits as a huge count and
        // walks off the end freeing whatever follows.
        Signedness::Signed,
        CountedLoopLabels {
            header: labels::LL_ARR_FREE_HEADER_BB,
            body: labels::LL_ARR_FREE_BODY_BB,
            cont: labels::LL_ARR_FREE_CONT_BB,
            exit: labels::LL_ARR_FREE_EXIT_BB,
            iv: labels::LL_ARR_FREE_IV,
            test: labels::LL_ARR_FREE_IN_RANGE,
            next: labels::LL_ARR_FREE_NEXT,
        },
    )?;
    let iv = walk.iv();
    // SAFETY: `iv` is bounded by the `SLT iv, len_val` header check above
    // (this block only runs when `iv < len`), and `len_val` was read from
    // the buffer's own length header — which only a header-bearing dynamic
    // array carries, the entry invariant of this walk. So `arr_ptr[iv]`
    // lands inside the element storage, discharging the `inbounds`
    // obligation `element_gep` carries; the walk's own header read rests
    // on the same layout invariant. The GEP computes an address
    // without dereferencing.
    let slot_gep = unsafe {
        cg.ir().element_gep(
            ElemGep::Flat(opaque_ptr_ty.into()),
            arr_ptr,
            iv,
            labels::LL_ARR_FREE_SLOT_GEP,
        )?
    };
    let elem = cg.ir().load_ptr_at(slot_gep, labels::LL_ARR_FREE_ELEM)?;
    // An unwritten capacity slot is zeroed, so a slot can hold null whatever
    // its element type says; the release runs only on the ones that hold
    // something.
    let slot = NullGuard::open(
        &cg.ir(),
        elem,
        NullGuardLabels {
            test: labels::LL_ARR_FREE_IS_NULL,
            work: labels::LL_ARR_FREE_CLEANUP_BB,
            join: labels::LL_ARR_FREE_SLOT_DONE_BB,
        },
    )?;
    body(cg, elem)?;
    slot.close(&cg.ir())?;
    walk.close(&cg.ir())?;
    Ok(())
}

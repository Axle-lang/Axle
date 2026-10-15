//! `HirStmtKind::FreeArray` lowering — release a dynamic-array buffer with an
//! optional per-element cleanup walk.
//!
//! The walk loads each slot, skips a null one (sparse capacity), runs the
//! per-slot emission the sema-stamped [`ArrayElementCleanup`] tag selects, then
//! releases the buffer. The tag → emission table, and the array layout
//! (`[ capacity | length ] [ T x capacity ]`) the walk reads its length from,
//! are in the memory lifecycle page.
//!
//! A null guard wraps the whole teardown: the walk reads the length header and
//! the base free computes `arr_ptr` less the header, both UB on a null buffer,
//! and a null slot is reachable (a zero-init'd never-set array field). The
//! buffer's allocator tier is known only at runtime — an owned `T[]` may hold a
//! libc or an mmap'd huge buffer — so the release routes through the tier
//! dispatcher rather than handing an mmap'd buffer to `libc::free`; the byte
//! size it passes along is recomputed from the capacity header only in a build
//! that reports it. The walk's length compare is
//! **signed**, because that length comes out of the heap header: a corrupted
//! header with its top bit set ends the walk at once, where an unsigned compare
//! reads the same bits as a huge count and walks off the end.

use axle_common::abi::{fn_name, symbol};
use axle_common::limits::{ARRAY_HEADER_KIND, ARRAY_HEADER_SIZE};
use axle_common::IntBits;
use axle_hir::{ArrayElementCleanup, HirExpr, HirType};

use axle_codegen_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::ir::{ElemGep, Int, Pointer};
use axle_codegen_kernel::regions::{CountedLoop, CountedLoopLabels, NullGuard, NullGuardLabels};

use super::refcount::{self, PointerNullability};
use super::runtime_call::RuntimeCall;
use super::tier_resolver::emit_buffer_free;
use super::{dtor, transitions, ProgramCodegen};
use crate::abi_resolver::runtime_symbol;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::mem::{
    array_total_bytes, dynamic_array_alloc_base, ArraySize, CountBound, ObjectHeaders,
};
use crate::hir_codegen::FreedSizeReport;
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
/// free is always emitted. Apart from [`lower_free_array`] so a caller holding
/// the raw union pointer of a `T[]` enum payload (`stmt::drop_enum`) reuses the
/// exact per-element walk with no HIR expression to lower.
pub(in crate::hir_codegen) fn lower_free_array_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: Pointer<'ctx>,
    arr_ty: &HirType,
    element_cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    // Null guard: the element walk reads the length header and the base free
    // computes `arr_ptr - 16`, both UB on a null buffer (a zero-init'd never-set
    // array field, or a reclaim before the first store). `free(NULL)` alone would
    // be a no-op, but the header GEP is not.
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
                emit_dtor_then_free(cg, Some(class), slot_ptr, FreeDoor::Frame)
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

    // The user pointer sits past the `[ capacity | length ]` header; the free
    // releases the real base 16 bytes below. A `T[]` may hold either a libc or an
    // mmap'd huge buffer — a tier known only at runtime — so the free recovers the
    // exact byte size from the capacity header and routes through `huge_free`.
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
        compare: labels::LL_ARR_FREE_GUARD_NULL,
        work: labels::LL_ARR_FREE_WORK_BB,
        join: labels::LL_ARR_FREE_DONE_BB,
    }
}

/// Tier-correct release of a dynamic-array backing buffer whose allocator is
/// only known at runtime (an owned `T[]` field or local may hold either a
/// libc buffer or an mmap'd huge one, depending on the size of the value
/// last stored — a fact no static per-field stamp can carry). Calls
/// `__axle_runtime_huge_free(base, n)`, which `munmap`s a recorded huge mapping
/// and `libc::free`s anything else; the runtime tells the two apart by its own
/// mapping record, so `n` is informational — the exact byte size the paired
/// allocation used (`array_total_bytes`, the same formula) in a build that
/// reports it, zero otherwise. Falls back to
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
    base: Pointer<'ctx>,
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
    let n = freed_byte_size(cg, elem, base)?;
    let sym = runtime_symbol(fn_name::HUGE_FREE)?;
    RuntimeCall::new(cg, sym)
        .arg(base)
        .arg(n)
        .build(labels::LL_HUGE_FREE_CALL)?;
    Ok(())
}

/// The byte size an array release hands `huge_free`.
///
/// Recomputed from the capacity header only when the build reports it
/// ([`FreedSizeReport::Reported`]); otherwise a constant zero, because the
/// runtime release ignores the argument and the load, shift and add would be
/// dead work on every teardown.
fn freed_byte_size<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    base: Pointer<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    if cg.opts.freed_size == FreedSizeReport::Unreported {
        return Ok(cg.ir().const_exact(i64_ty, 0)?);
    }
    // The capacity slot *is* the allocation base: `base` is `arr_ptr` less
    // `ARRAY_HEADER_SIZE`, and `limits.rs` pins `ARRAY_HEADER_SIZE ==
    // -ARRAY_CAP_OFFSET` with a `const _` assert, so one address keeps one name.
    let cap_ty = cg.ir().int_type_of(ARRAY_HEADER_KIND);
    let cap = cg.ir().load(cap_ty, base, labels::LL_ARR_FREE_CAP)?;
    array_total_bytes(
        cg,
        ArraySize {
            count: cap,
            elem,
            header: ARRAY_HEADER_SIZE,
            // The teardown has no count *expression* to have proved anything
            // about, but needs none: this capacity is in the header because an
            // allocation sized it, trapping rather than wrapping.
            bound: CountBound::HeaderRoundTrip,
        },
    )
}

/// Per-slot `axle_string_free` for an owned `string` element. The mirror
/// of the per-slot refcount drop without the last-strong / dtor branch: a
/// `string` carries no refcount header and no user destructor, so the slot
/// is released in one call. The walk only reaches this for a non-null slot
/// (its null-skip), and the runtime's `axle_string_free` no-ops on a
/// literal (the static length-tag), so no guard is needed here.
pub(in crate::hir_codegen) fn emit_free_string_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    slot_ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let free_sym = runtime_symbol(fn_name::STRING_FREE)?;
    RuntimeCall::new(cg, free_sym)
        .arg(slot_ptr)
        .build(labels::LL_ARR_FREE_STRING_CALL)?;
    Ok(())
}

/// How the trailing `free` of [`emit_dtor_then_free`] is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum FreeDoor {
    /// Through [`RuntimeCall`], which keeps the enclosing function's arena
    /// cursor in step around the call — every site inside a lowered body.
    Frame,
    /// A plain declared call, for a function holding no arena frame (a spawn
    /// thunk, whose cursor belongs to the launching function).
    Detached,
}

/// `<class>::__dtor(ptr)` (when `class` is `Some` and a destructor is
/// registered) then `libc::free(ptr)`. The single dtor-then-free path: the
/// `FreeArray` per-slot walk, the `DropOwnedObject` teardown
/// ([`super::free::lower_drop_owned_object`], `class` possibly `None`), and a
/// spawn thunk's discarded owned result ([`FreeDoor::Detached`]).
///
/// The dtor lookup is silent when the class has none registered — only
/// classes with a dtor reach `DtorThenFree`, so a missing entry would
/// surface elsewhere as a sema/codegen drift.
pub(in crate::hir_codegen) fn emit_dtor_then_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: Option<axle_hir::TypeId>,
    ptr: Pointer<'ctx>,
    door: FreeDoor,
) -> Result<(), CodegenError> {
    if let Some(class) = class {
        dtor::emit_if_any(cg, class, ptr)?;
    }
    match door {
        FreeDoor::Frame => {
            let free_sym = runtime_symbol(fn_name::FREE)?;
            RuntimeCall::new(cg, free_sym)
                .arg(ptr)
                .build(labels::LL_FREE_CALL)?;
        }
        FreeDoor::Detached => {
            let free_fn = cg.declare_runtime(symbol::FREE)?;
            cg.ir()
                .call(free_fn, &CallArgs::new().and(ptr), labels::LL_FREE_CALL)?;
        }
    }
    Ok(())
}

/// Emit the per-element cleanup loop : load the array length from
/// the `ARRAY_LEN_OFFSET` header slot, iterate `0..len`, load each
/// slot's pointer, run `body` for every non-null slot.
fn emit_element_walk<'ctx, 'hir, F>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: Pointer<'ctx>,
    mut body: F,
) -> Result<(), CodegenError>
where
    F: FnMut(&mut ProgramCodegen<'ctx, 'hir>, Pointer<'ctx>) -> Result<(), CodegenError>,
{
    let i64_ty = cg.types().int(IntBits::B64);
    let opaque_ptr_ty = cg.pointer_type();

    // The kernel's length door owns the offset and the SAFETY of the backward
    // GEP, so the free walk, the header write and the bounds guard all reach
    // the slot through one layout table.
    let len_ptr = cg
        .ir()
        .array_len_field(arr_ptr, labels::LL_ARR_FREE_LEN_GEP)?;
    let len_val = cg.ir().load_int_at(len_ptr, labels::LL_ARR_FREE_LEN)?;

    // Entry-block alloca: `emit_element_walk` can run inside a user loop (a
    // dynamic array declared-and-freed each iteration), so a body-positioned
    // counter slot would overflow the stack. The loop re-initialises it to 0.
    let i_slot = cg.entry_slot(i64_ty.into(), labels::LL_ARR_FREE_I_SLOT)?;
    let walk = CountedLoop::open(
        &cg.ir(),
        i_slot,
        len_val,
        // Signed, where every other buffer walk reads its count unsigned: this
        // length comes from the heap header, not a register the compiler filled,
        // so a corrupted top bit ends the walk at once instead of walking off.
        Signedness::Signed,
        CountedLoopLabels {
            header: labels::LL_ARR_FREE_HEADER_BB,
            body: labels::LL_ARR_FREE_BODY_BB,
            latch: labels::LL_ARR_FREE_LATCH,
            exit: labels::LL_ARR_FREE_EXIT_BB,
            iv: labels::LL_ARR_FREE_IV,
            compare: labels::LL_ARR_FREE_IN_RANGE,
            next: labels::LL_ARR_FREE_NEXT,
        },
    )?;
    let iv = walk.iv();
    let inside = InBounds::assume_static(
        iv,
        "the loop header's `iv < len` gates this block, and len was read from the buffer's own \
         length header — which only a header-bearing dynamic array carries, this walk's entry \
         invariant",
    );
    let slot_gep = cg.ir().element_addr(
        ElemGep::Flat(opaque_ptr_ty.into()),
        arr_ptr,
        iv,
        IndexProof::Bounded(inside),
        labels::LL_ARR_FREE_SLOT_GEP,
    )?;
    let elem = cg.ir().load_ptr_at(slot_gep, labels::LL_ARR_FREE_ELEM)?;
    // An unwritten capacity slot is zeroed, so a slot can hold null whatever
    // its element type says; the release runs only on the ones that hold
    // something.
    let slot = NullGuard::open(
        &cg.ir(),
        elem,
        NullGuardLabels {
            compare: labels::LL_ARR_FREE_IS_NULL,
            work: labels::LL_ARR_FREE_CLEANUP_BB,
            join: labels::LL_ARR_FREE_SLOT_DONE_BB,
        },
    )?;
    body(cg, elem)?;
    slot.close(&cg.ir())?;
    walk.close(&cg.ir())?;
    Ok(())
}

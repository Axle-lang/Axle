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
//! and a null buffer is reachable (a zero-init'd never-set array field). The
//! buffer's allocator tier is known only at runtime (an owned `T[]` may hold a
//! libc or an mmap'd huge buffer), so the release routes through the tier
//! dispatcher rather than handing an mmap'd buffer to `libc::free`. The walk's
//! length compare is **signed**: the length comes out of the heap header, and a
//! corrupted header with its top bit set must end the walk at once instead of
//! reading as a huge count.

use axle_common::abi::symbol;
use axle_common::limits::{ARRAY_HEADER_KIND, ARRAY_HEADER_SIZE};
use axle_common::IntBits;
use axle_hir::{ArrayElementCleanup, HirExpr, HirType};

use axle_codegen_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::ir::{ElemGep, Int, Pointer};
use axle_codegen_kernel::regions::{CountedLoop, CountedLoopLabels, NullGuard, NullGuardLabels};

use super::refcount::{self, PointerNullability};
use super::tier_resolver::emit_buffer_free;
use super::{dtor, trait_drop, transitions};
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::mem::{
    array_total_bytes, dynamic_array_alloc_base, ArraySize, CountBound, ObjectHeaders,
};
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::{ProgramCodegen, ReleaseSize};
use crate::labels;

/// `HirStmtKind::FreeArray` (scope-exit and field teardown): evaluates
/// `ptr_expr` and delegates to [`lower_free_array_ptr`].
pub(in crate::hir_codegen) fn lower_free_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr_expr: &HirExpr,
    element_cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr_expr)?;
    let arr_ptr = v.expect_pointer("free_array")?;
    lower_free_array_ptr(cg, arr_ptr, &ptr_expr.ty, element_cleanup)
}

/// Releases the array at `arr_ptr` (static type `arr_ty`, an `Array { elem, .. }`):
/// the per-slot walk `element_cleanup` selects, then the tier-correct buffer
/// free, which is always emitted. Separate from [`lower_free_array`] so a caller
/// holding the raw union pointer of a `T[]` enum payload (`stmt::drop_enum`)
/// reuses the walk with no HIR expression to lower.
pub(in crate::hir_codegen) fn lower_free_array_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: Pointer<'ctx>,
    arr_ty: &HirType,
    element_cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    // `free(NULL)` alone would be a no-op, but the header GEP and length read are not.
    let guard = NullGuard::open(&cg.ir(), arr_ptr, null_guard_labels())?;
    match element_cleanup {
        ArrayElementCleanup::None => {}
        ArrayElementCleanup::RefcountDec(class, atomicity) => {
            let class = *class;
            let atomicity = *atomicity;
            emit_element_walk(cg, arr_ptr, move |cg, slot_ptr| {
                // An unwritten capacity slot is zero-initialised (sema's
                // `DataInit::Zeroed` contract), so even a non-nullable `Shared<U>`
                // element can be null here.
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
            // Only the weak reference is released; the `U` a live strong owner
            // still holds is never touched.
            emit_element_walk(cg, arr_ptr, transitions::emit_weak_dec_slot)?;
        }
        ArrayElementCleanup::TraitObject(trait_id) => {
            let trait_id = *trait_id;
            emit_element_walk(cg, arr_ptr, move |cg, slot_ptr| {
                // The walk already skipped a null slot.
                trait_drop::release(cg, trait_id, slot_ptr, PointerNullability::NonNull)
            })?;
        }
    }

    // The user pointer sits past the header; the allocation base is below it.
    let base = dynamic_array_alloc_base(cg, arr_ptr)?;
    free_dynamic_array_buffer(cg, arr_ty, base)?;
    guard.close(&cg.ir())?;
    Ok(())
}

/// The labels every array-buffer release opens its null guard with. One
/// producer, because `FreeArray`, `DropArray` and the `T[]` branch of `free` are
/// the same operation seen from three statements.
pub(in crate::hir_codegen) fn null_guard_labels() -> NullGuardLabels<'static> {
    NullGuardLabels {
        compare: labels::LL_ARR_FREE_GUARD_NULL,
        work: labels::LL_ARR_FREE_WORK_BB,
        join: labels::LL_ARR_FREE_DONE_BB,
    }
}

/// Releases a dynamic-array backing buffer whose allocator is known only at
/// runtime: an owned `T[]` may hold a libc or an mmap'd huge buffer depending on
/// the size last stored, which no static per-field stamp can carry. Calls
/// `__axle_runtime_huge_free(base, n)`, which `munmap`s a recorded huge mapping
/// and `libc::free`s anything else; the runtime tells them apart by its own
/// mapping record, so `n` is informational (see [`freed_byte_size`]). Falls back
/// to a plain libc free when the element type has no sized array storage
/// (unreachable for a real `FreeArray`, whose subject is a dynamic `T[]`).
///
/// Shared with [`super::free::lower_free`] so a hand-written `drop arr` on a
/// dynamic `T[]` takes the same tier dispatcher as the inserted teardown;
/// handing an mmap'd buffer to `libc::free` is the mismatch this rules out.
pub(super) fn free_dynamic_array_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ty: &HirType,
    base: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    // Without the allocation's byte size, release as libc rather than guess a
    // `munmap` length.
    let Some(elem) = arr_ty.array_element() else {
        return emit_buffer_free(cg, base, None);
    };
    if cg.mcg.type_mapper.array_elem_storage_type(elem).is_err() {
        return emit_buffer_free(cg, base, None);
    }
    let n = freed_byte_size(cg, elem, base)?;
    RuntimeCall::new(cg, symbol::HUGE_FREE)
        .arg(base)
        .arg(n)
        .build(labels::LL_HUGE_FREE_CALL)?;
    Ok(())
}

/// The byte size an array release hands `huge_free`: the one the paired
/// allocation used (`array_total_bytes`, same formula) when the build reports it
/// ([`ReleaseSize::Reported`]), else constant zero, since the release ignores the
/// argument and recomputing it would be dead work on every teardown.
fn freed_byte_size<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    base: Pointer<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    if cg.opts.freed_size == ReleaseSize::Unreported {
        return Ok(cg.ir().const_exact(i64_ty, 0)?);
    }
    // The capacity slot is the allocation base: `limits` pins
    // `ARRAY_HEADER_SIZE == -ARRAY_CAP_OFFSET`.
    let cap_ty = cg.ir().int_type_of(ARRAY_HEADER_KIND);
    let cap = cg.ir().load(cap_ty, base, labels::LL_ARR_FREE_CAP)?;
    array_total_bytes(
        cg,
        ArraySize {
            count: cap,
            elem,
            header: ARRAY_HEADER_SIZE,
            // The capacity is in the header because an allocation sized it,
            // trapping rather than wrapping.
            bound: CountBound::HeaderRoundTrip,
        },
    )
}

/// Releases an owned `string` slot in one call: a `string` has no refcount
/// header and no destructor. The walk reaches it only for a non-null slot, and
/// `axle_string_free` no-ops on a literal (the static length tag), so no guard
/// is needed.
pub(in crate::hir_codegen) fn emit_free_string_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    slot_ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, symbol::STRING_FREE)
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

/// Runs `class`'s destructor on `ptr` (when `class` is `Some` and has one), then
/// `libc::free`s it. The single dtor-then-free path of the `FreeArray` walk, the
/// `DropOwnedObject` teardown ([`super::free::lower_drop_owned_object`], `class`
/// possibly `None`) and a spawn thunk's discarded owned result
/// ([`FreeDoor::Detached`]).
///
/// A class with no destructor is skipped: `dtor::emit_if_any` owns that
/// decision, and the allocation is still freed. A class reaches `DtorThenFree`
/// whenever the slot owns a heap instance, destructor or not.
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
            RuntimeCall::new(cg, symbol::FREE)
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

/// Runs `body` on every non-null slot pointer of `0..len`, the length read from
/// the `ARRAY_LEN_OFFSET` header slot.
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

    // The kernel's length door owns the header offset and its SAFETY.
    let len_ptr = cg
        .ir()
        .array_len_field(arr_ptr, labels::LL_ARR_FREE_LEN_GEP)?;
    let len_val = cg.ir().load_int_at(len_ptr, labels::LL_ARR_FREE_LEN)?;

    // Entry-block slot: the walk can run inside a user loop, where a
    // body-positioned alloca would grow the stack per iteration.
    let i_slot = cg.entry_slot(i64_ty.into(), labels::LL_ARR_FREE_I_SLOT)?;
    let walk = CountedLoop::open(
        &cg.ir(),
        i_slot,
        len_val,
        // Signed, unlike the other buffer walks: see the module docs.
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
    // Unwritten capacity slots are zeroed, so any slot can be null.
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

//! `new T[count]` — typed-count array allocation on the heap.
//!
//! The buffer carries a `[ i64 capacity | i64 length ]` prefix
//! (`ARRAY_HEADER_SIZE`); the pointer handed back points **past** it, so every
//! scalar / SIMD index GEP addresses element 0 directly. The dynamic bounds guard
//! reads the length at `ptr - 8`, and `Free` / `FreeArray` recover the libc
//! allocation base via [`dynamic_array_alloc_base`] before releasing it.
//!
//! A site sema stamped [`HirAllocStrategy::StackAlloca`] is no allocation: the
//! same header and user pointer, in an entry-block slot (see
//! [`super::frame_buffer`]).
//!
//! Sema rejects a non-integer count. A count of zero is a valid empty
//! allocation: the header is always present, so the request is `header + 0`
//! bytes, never a platform-dependent `malloc(0)`.
//!
//! A **negative** count is refused when it becomes readable, by two mechanisms.
//! A compile-time constant is read while compiling, so no runtime test can guard
//! it: `hir_checks::allocation_count` refuses it (E0762). A count known only at
//! run time would underflow to a huge size on the unsigned multiply, so the
//! `count >= 0` guard turns a garbage allocation into a clean abort at the call
//! site.
//!
//! The guard is elided only when sema's
//! `axle_sema::hir_analyses::alloc_routing::strategy::decide_new_array` proves
//! the count is a non-negative literal and stamps [`ArrayCountCheck::None`].
//! Every other count carries [`ArrayCountCheck::RequireNonNegative`], a
//! negative literal included: the stamp answers "is this literal non-negative",
//! and reading it as "sema handles the constant case" would derive a second fact
//! from the node.

use axle_common::abi::symbol;
use axle_common::limits::{ALLOCATION_ALIGN, ARRAY_HEADER_SIZE};
use axle_common::IntBits;
use axle_hir::{
    ArrayCountCheck, CopyBounds, DataInit, HirAllocStrategy, HirExpr, HirReallocSource, HirType,
};

use axle_codegen_kernel::annotate::ProvenAlignment;
use axle_codegen_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::{IntCmp, Signedness};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{ElemGep, Int, Pointer, Value};

use super::frame_buffer::frame_array;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::tier_resolver::{resolve_tier, TierOps};
use crate::hir_codegen::mem::array_size::{
    array_total_bytes, widen_count_to_i64, ArraySize, CountBound,
};
use crate::hir_codegen::mem::{
    array_alloc_guards, dynamic_array_alloc_base, realloc_guard, ObjectHeaders,
};
use crate::hir_codegen::read::program::proven_count_ceiling;
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// `new T[count]`: a heap array that outlives the asking function, holding
/// the `[ capacity | length ]` header plus `count * sizeof(T)` data bytes.
/// Returns the pointer to element 0 (past the header), or in the shared tier the
/// handle, which addresses the header itself (see [`new_array_core`]).
///
/// Emits a runtime `count >= 0` guard when sema stamped
/// `ArrayCountCheck::RequireNonNegative` (see the module docs).
///
/// `strategy` is the sema-stamped tier. A constant `new T[N]` whose total
/// reaches `HUGE_PAGE_MIN_BYTES` is stamped [`HirAllocStrategy::HugeAlloc`] and
/// must come from `__axle_runtime_huge_alloc`, because the paired scope-exit
/// `DropArray { free_size: Some(total) }` releases it via
/// `__axle_runtime_huge_free` (an `munmap` on Linux); libc `malloc` there would
/// be a deallocator mismatch.
pub(in crate::hir_codegen) fn new_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
    strategy: HirAllocStrategy,
    runtime_check: ArrayCountCheck,
    init: DataInit,
    supersedes: Option<&HirReallocSource>,
) -> Result<Value<'ctx>, CodegenError> {
    // Lowered before the count so the superseded pointer is read from the
    // binding that names it; `realloc` may move the block.
    let superseded = supersedes
        .map(|source| {
            let old = downcast::expect_ptr(
                cg.lower_expr(&source.old)?,
                msg::NEW_ARRAY_SUPERSEDED_NOT_A_POINTER,
            )?;
            let preserved = cg.lower_int(&source.preserved)?;
            Ok::<_, CodegenError>((source, old, preserved))
        })
        .transpose()?;
    let count_raw = cg.lower_int(count)?;
    // At the source width: widened, a negative count would slip past the signed
    // test.
    if matches!(runtime_check, ArrayCountCheck::RequireNonNegative) {
        array_alloc_guards::emit_count_guard(cg, count_raw)?;
    }
    // Read here, the one place holding the count's HIR node.
    let bound = match proven_count_ceiling(cg, count.id) {
        Some(hi) => CountBound::Ceiling(hi),
        None => CountBound::Unproven,
    };
    let count = widen_count_to_i64(cg, count_raw)?;
    let supersedes = match superseded {
        Some((_, old, preserved)) => Some(Superseded {
            old,
            preserved: widen_count_to_i64(cg, preserved)?,
        }),
        None => None,
    };
    // The replaced copy's guard, before the `realloc` while the old buffer can
    // be measured.
    if let Some((source, old_user, _)) = superseded {
        if source.copy_bounds == CopyBounds::Checked {
            realloc_guard::emit_realloc_copy_guard(cg, old_user, &source.preserved, count)?;
        }
    }
    new_array_core_with(
        cg,
        ArrayAlloc {
            elem,
            count,
            strategy,
            init,
            supersedes,
            bound,
        },
    )
}

/// The buffer a `realloc` carries forward into the new allocation.
#[derive(Clone, Copy)]
struct Superseded<'ctx> {
    /// Its user pointer.
    old: Pointer<'ctx>,
    /// How many elements the replaced copy preserved: the prefix of the new
    /// buffer that holds old contents, so the part of a zeroed buffer that still
    /// owes a clear starts right after it.
    preserved: Int<'ctx>,
}

/// One heap-array allocation's inputs.
struct ArrayAlloc<'ctx, 'a> {
    /// The element type whose storage size the byte request is built from.
    elem: &'a HirType,
    /// The i64-widened, non-negative element count.
    count: Int<'ctx>,
    /// The tier stamped by `alloc_routing`, which pairs allocator with
    /// deallocator.
    strategy: HirAllocStrategy,
    init: DataInit,
    /// The buffer this allocation supersedes, when the realloc recogniser
    /// stamped one.
    supersedes: Option<Superseded<'ctx>>,
    /// What is known about how large the count can get; decides whether the
    /// byte-size arithmetic keeps its overflow trap.
    bound: CountBound,
}

/// The `[ header | data ]` heap array for an already-lowered, i64-widened,
/// non-negative element `count`, returned as the user pointer past the header.
/// In the shared tier the handle is the header's own address instead, so the
/// refcount header sits right in front of what a handle addresses and
/// `CastKind::SharedArrayPayload` steps from there to the elements.
///
/// Shared by [`new_array`] (which lowers and guards the count first) and the
/// dynamic `T[]` literal (`aggregates::array::heap_array_init`, whose constant
/// count needs no runtime guard).
pub(in crate::hir_codegen) fn new_array_core<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: Int<'ctx>,
    strategy: HirAllocStrategy,
    init: DataInit,
) -> Result<Value<'ctx>, CodegenError> {
    new_array_core_with(
        cg,
        ArrayAlloc {
            elem,
            count,
            strategy,
            init,
            supersedes: None,
            // The count is already a value with no HIR node to look a proof up
            // on: a literal's constant count folds ahead of the bound, and a
            // spread or join total keeps its guard.
            bound: CountBound::Unproven,
        },
    )
}

/// [`new_array_core`], growing the buffer this allocation **supersedes** when
/// sema stamped one ([`axle_hir::HirReallocSource`]) through `realloc`, which
/// carries the old contents itself. The recogniser deleted the explicit copy and
/// free, so ignoring the field leaves the new buffer holding whatever the
/// allocator last left.
fn new_array_core_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    alloc: ArrayAlloc<'ctx, '_>,
) -> Result<Value<'ctx>, CodegenError> {
    let ArrayAlloc {
        elem,
        count,
        strategy,
        init,
        supersedes,
        bound,
    } = alloc;
    // A frame buffer has no tier, allocator call or release; it is zeroed in
    // place when asked, and sema never supersedes one, so that refusal is drift.
    if matches!(strategy, HirAllocStrategy::StackAlloca) {
        if supersedes.is_some() {
            return Err(internal_err(msg::NEW_ARRAY_FRAME_SLOT_NEEDS_HEAP));
        }
        return frame_array(cg, elem, count, init);
    }
    let ops = resolve_tier(strategy)?;
    let total = array_total_bytes(
        cg,
        ArraySize {
            count,
            elem,
            header: ops.header_size,
            bound,
        },
    )?;
    // The base holds the `i64` header, so the claim is the allocators'
    // guarantee, not the element's own alignment.
    let align = ProvenAlignment::claim(ALLOCATION_ALIGN)?;
    let base = match supersedes {
        Some(old) => emit_buffer_realloc(cg, total, align, old.old)?,
        None => emit_buffer_alloc(cg, strategy, &ops, total, align)?,
    };
    // The header records `length` over uninitialised data, so an owning-element
    // array's scope-exit walk would visit garbage pointers; zeroing makes it a
    // no-op. `base` is non-null since `emit_checked_alloc` aborts first. A
    // calloc tier hands the zeros over already, and a grown buffer already holds
    // its old contents, so only what lies past them is cleared (below), once the
    // header is laid.
    if init == DataInit::Zeroed && supersedes.is_none() && !strategy.zeroes_on_allocation() {
        let zero = cg.types().int(IntBits::B8).const_zero();
        cg.memset_buffer(base, align.bytes(), zero, total)?;
    }
    let elements = write_array_header(cg, base, count)?;
    if let (DataInit::Zeroed, Some(old)) = (init, supersedes) {
        zero_grown_tail(cg, elem, elements, old.preserved, total)?;
    }
    let handle = match strategy {
        HirAllocStrategy::SharedAlloc => base,
        HirAllocStrategy::LibcMalloc
        | HirAllocStrategy::LibcCalloc
        | HirAllocStrategy::HugeAlloc
        | HirAllocStrategy::HugeCalloc => elements,
        HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => {
            return Err(internal_err(msg::NEW_ARRAY_UNEXPECTED_TIER));
        }
    };
    Ok(handle.into())
}

/// Clears the part of a grown buffer that lies past the `preserved` elements the
/// replaced copy carried over, so a `realloc` of a zeroed buffer ends in the
/// same state as an allocation plus a copy would have: old contents first,
/// zeros after.
///
/// `realloc` keeps only what the old block held and leaves the rest to the
/// allocator, and the old block may have held more than the copy preserved, so
/// the clear starts at `preserved`, not at the old length.
fn zero_grown_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    elements: Pointer<'ctx>,
    preserved: Int<'ctx>,
    total: Int<'ctx>,
) -> Result<(), CodegenError> {
    // A copy count of zero or less copied nothing and the guard lets it through
    // ([`super::realloc_guard`]), so it keeps nothing here: left negative, the
    // tail would start before the elements and clear the header.
    let zero_count = cg.types().int(IntBits::B64).const_zero();
    let preserved = cg.ir().int_max(
        Signedness::Signed,
        preserved,
        zero_count,
        labels::LL_REALLOC_PRESERVED_FLOOR,
    )?;
    let kept = array_total_bytes(
        cg,
        ArraySize {
            count: preserved,
            elem,
            header: ARRAY_HEADER_SIZE,
            bound: CountBound::Unproven,
        },
    )?;
    let tail_len = cg.ir().int_sub(total, kept, labels::LL_REALLOC_TAIL_LEN)?;
    let storage = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    let tail = cg.ir().element_addr(
        ElemGep::Flat(storage),
        elements,
        preserved,
        IndexProof::Bounded(InBounds::assume_static(
            preserved,
            "the preserved count never exceeds the grown buffer: the copy the realloc replaces wrote that many slots into it",
        )),
        labels::LL_REALLOC_TAIL_ADDR,
    )?;
    let zero = cg.types().int(IntBits::B8).const_zero();
    cg.memset_buffer(tail.ptr(), 1, zero, tail_len)
}

/// Grows the block behind `old_user` to `total` bytes and returns the new
/// **header base**.
///
/// One runtime call, `__axle_runtime_buffer_realloc`: a libc block grows in place
/// while a huge-tier mapping is copied into a fresh block, and which one it is
/// depends on the platform and the size actually stored, not on the sema tier. A
/// bare `libc::realloc` aborts on a mapping's base (`realloc(): invalid
/// pointer`), which this helper makes unrepresentable.
///
/// It takes the header base (`old_user` walked back to `ARRAY_CAP_OFFSET`) and
/// the caller rewrites the header as on the fresh path; the old contents come
/// across.
fn emit_buffer_realloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    total: Int<'ctx>,
    align: ProvenAlignment,
    old_user: Pointer<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    // The base `free` would get. A first growth arrives null, which must pass
    // through unoffset (`realloc(NULL, n)` is `malloc(n)`).
    let raw_base = dynamic_array_alloc_base(cg, old_user)?;
    let ptr_ty_null = cg.pointer_type();
    let is_null = cg.ir().ptr_compare(
        IntCmp::Eq,
        old_user,
        ptr_ty_null.const_null(),
        labels::LL_REALLOC_OLD_IS_NULL,
    )?;
    let old_base = cg.ir().select(
        is_null,
        ptr_ty_null.const_null(),
        raw_base,
        labels::LL_REALLOC_OLD_BASE,
    )?;
    let grow = cg.declare_runtime(symbol::BUFFER_REALLOC)?;
    cg.emit_checked_alloc(grow, &CallArgs::new().and(old_base).and(total), align, None)
}

/// The raw `[ header | data ]` buffer for the sema-stamped tier. `HugeAlloc` is
/// `__axle_runtime_huge_alloc(i64)` (freed by `__axle_runtime_huge_free`);
/// `LibcMalloc` goes through the shared `malloc` choke point so the module
/// carries one `malloc` signature.
///
/// `new T[count]` is uninitialised, so only the malloc-family tiers back it.
/// [`resolve_tier`] rejects the storage-only tiers; a calloc tier here is
/// sema/codegen drift, refused rather than collapsed to libc `malloc`, which
/// would mismatch the paired scope-exit free.
fn emit_buffer_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strategy: HirAllocStrategy,
    ops: &TierOps,
    total: Int<'ctx>,
    align: ProvenAlignment,
) -> Result<Pointer<'ctx>, CodegenError> {
    match strategy {
        HirAllocStrategy::HugeAlloc => {
            let huge = cg.declare_runtime(ops.allocator)?;
            // The huge tier is stamped only for a constant total, so the byte
            // count can be stated to LLVM.
            cg.emit_checked_alloc(
                huge,
                &CallArgs::new().and(total),
                align,
                total.zero_extended(),
            )
        }
        // The calloc flavour of either tier, zeros included: `nmemb * size == total`,
        // so one member of `total` bytes states the request without a second
        // multiply, and the byte total stays the last operand, where it sits on a
        // plain `malloc` call.
        HirAllocStrategy::HugeCalloc | HirAllocStrategy::LibcCalloc => {
            let calloc = cg.declare_runtime(ops.allocator)?;
            let i64_ty = cg.types().int(IntBits::B64);
            let one_member = cg.ir().const_exact(i64_ty, 1)?;
            cg.emit_checked_alloc(
                calloc,
                &CallArgs::new().and(one_member).and(total),
                align,
                total.zero_extended(),
            )
        }
        HirAllocStrategy::LibcMalloc => cg.emit_libc_malloc(total, align),
        // `share new T[n]`: aborts on OOM, and returns the payload
        // past the refcount header, where the array header is laid.
        HirAllocStrategy::SharedAlloc => {
            let shared = RuntimeCall::new(cg, ops.allocator)
                .arg(total)
                .build_basic(labels::LL_SHARED_ALLOC)?;
            Ok(downcast::expect_ptr(
                shared,
                "axle_shared_alloc returns a pointer",
            )?)
        }
        // The storage-only tiers were refused by `resolve_tier`.
        HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => Err(internal_err(msg::NEW_ARRAY_UNEXPECTED_TIER)),
    }
}

/// Writes the `[ capacity | length ]` header (both `count`, for a fresh
/// `new T[n]`) and returns the user pointer (`base + ARRAY_HEADER_SIZE`).
/// The slots are addressed off that pointer through the offsets the free path and
/// the bounds guard read.
pub(super) fn write_array_header<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base: Pointer<'ctx>,
    count: Int<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    // SAFETY: `base` is the start of a buffer allocated with the header in front
    // of its payload, so the header step stays inside the allocation.
    let user = unsafe {
        cg.ir()
            .payload_past_header(base, ARRAY_HEADER_SIZE, labels::LL_ARR_HDR_USER_GEP)
    }?;
    let cap_slot = cg.ir().array_cap_field(user, labels::LL_ARR_HDR_CAP_GEP)?;
    cg.ir().store_at(cap_slot, count)?;
    let len_slot = cg.ir().array_len_field(user, labels::LL_ARR_HDR_LEN_GEP)?;
    cg.ir().store_at(len_slot, count)?;
    Ok(user)
}

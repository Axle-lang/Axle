//! `malloc<T>(count)` — typed-count array allocation on the heap.
//!
//! The buffer carries a 16-byte `[ i64 capacity | i64 length ]`
//! prefix (`ARRAY_HEADER_SIZE`); the pointer handed back to the rest
//! of codegen points **past** that header, so every scalar / SIMD
//! index GEP addresses element 0 directly. The dynamic bounds guard
//! reads the length at `ptr - 8`, and the `Free` / `FreeArray`
//! lowerings recover the libc allocation base via
//! [`dynamic_array_alloc_base`] before releasing it.
//!
//! A site sema stamped [`HirAllocStrategy::StackAlloca`] is no allocation: the
//! same header and user pointer, in an entry-block slot — see [`super::frame_buffer`].
//!
//! Sema rejects a non-integer count up front. A count of zero is a
//! valid empty allocation: the buffer always carries the
//! `[capacity|length]` header, so the real request is `header + 0`
//! bytes — never a platform-dependent `malloc(0)`.
//!
//! A **negative** count is refused at whichever moment it becomes
//! readable, and the two moments need two mechanisms. A count that is a
//! compile-time constant is read while compiling, so no runtime test can
//! be in front of it: `hir_checks::allocation_count` refuses it (E0762).
//! A count that is only a value at run time underflows to a huge size on
//! the unsigned-mul path inside LLVM, so the `count >= 0` guard below
//! turns "garbage allocation + eventual segfault on access" into a clean
//! abort at the offending call site.
//!
//! The guard is elided only when sema's
//! `axle_sema::hir_analyses::alloc_routing::strategy::decide_malloc_array` proves
//! the count is a non-negative literal (`>= 0`) and stamps
//! [`MallocRuntimeCheck::None`]. Every other count carries
//! [`MallocRuntimeCheck::RequireNonNegative`] and gets the guard, a
//! negative literal included — refused by sema already, but the stamp
//! answers "is this literal non-negative", and reading it as "the
//! constant case is handled elsewhere" would be deriving a second fact
//! from the node (CONV-001).

use axle_common::abi::symbol;
use axle_common::limits::{ALLOCATION_ALIGN, ARRAY_HEADER_SIZE};
use axle_common::IntBits;
use axle_hir::{
    CopyBounds, HirAllocStrategy, HirExpr, HirReallocSource, HirType, MallocRuntimeCheck,
};

use axle_codegen_kernel::annotate::ProvenAlignment;
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Int, Pointer, Value};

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

/// `malloc<T>(count)` — array allocation on the heap via the libc
/// `@malloc` declaration the single-element `HeapAlloc` path uses, so
/// the buffer survives the function that asked for it. Allocates the
/// `[ capacity | length ]` header plus `count * sizeof(T)` data bytes
/// and returns the pointer to element 0 (past the header) — or, in the shared
/// tier, the handle, which addresses the header itself (see
/// [`malloc_array_core`]).
///
/// Emits a runtime `count >= 0` guard when sema stamped
/// `MallocRuntimeCheck::RequireNonNegative` — see module docs.
///
/// `strategy` is the sema-stamped allocation tier. A constant
/// `malloc<T>(N)` whose total reaches `HUGE_PAGE_MIN_BYTES` is stamped
/// [`HirAllocStrategy::HugeAlloc`]: the buffer must come from the
/// huge-page allocator (`__axle_runtime_huge_alloc`) because the paired
/// scope-exit free sema inserts (`DropArray { free_size: Some(total) }`)
/// releases it via `__axle_runtime_huge_free` (an `munmap` on Linux).
/// Allocating such a buffer with libc `malloc` while freeing it with
/// `munmap` is a deallocator mismatch — silent heap corruption on
/// Linux. Codegen reads the stamped tier (CONV-001) rather than
/// re-deriving it from the size.
pub(in crate::hir_codegen) fn malloc_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
    strategy: HirAllocStrategy,
    runtime_check: MallocRuntimeCheck,
    zero_data: bool,
    supersedes: Option<&HirReallocSource>,
) -> Result<Value<'ctx>, CodegenError> {
    // Lowered before the count so the superseded pointer is read from the
    // binding that still names it: nothing bounds that pointer's life here,
    // and `realloc` may move the block.
    let superseded = supersedes
        .map(|source| {
            let old = downcast::expect_ptr(
                cg.lower_expr(&source.old)?,
                msg::MALLOC_ARRAY_SUPERSEDED_NOT_A_POINTER,
            )?;
            Ok::<_, CodegenError>((source, old))
        })
        .transpose()?;
    let count_raw = cg.lower_int(count)?;
    // Guard at the source width: after widening a negative count would
    // read as a huge positive value and slip past the `SLT 0` test.
    if matches!(runtime_check, MallocRuntimeCheck::RequireNonNegative) {
        array_alloc_guards::emit_count_guard(cg, count_raw)?;
    }
    // The proven ceiling is read here, the one place that still holds the count's
    // HIR node; everything downstream takes the bound.
    let bound = match proven_count_ceiling(cg, count.id) {
        Some(hi) => CountBound::Ceiling(hi),
        None => CountBound::Unproven,
    };
    let count = widen_count_to_i64(cg, count_raw)?;
    // The guard the replaced copy carried, kept in front of the `realloc`
    // while the old buffer is still there to measure.
    if let Some((source, old_user)) = superseded {
        if source.copy_bounds == CopyBounds::Checked {
            realloc_guard::emit_realloc_copy_guard(cg, old_user, &source.preserved, count)?;
        }
    }
    malloc_array_core_with(
        cg,
        ArrayAlloc {
            elem,
            count,
            strategy,
            zero_data,
            supersedes: superseded.map(|(_, old)| old),
            bound,
        },
    )
}

/// One heap-array allocation's inputs (CONV-014). Six values travelled
/// positionally through this path, three of them `bool`/`Option`-shaped; naming
/// them also gives the newly-threaded proven ceiling somewhere to sit that does
/// not lengthen the list again.
struct ArrayAlloc<'ctx, 'a> {
    /// Element type — the storage size the byte request is built from.
    elem: &'a HirType,
    /// The i64-widened, non-negative element count.
    count: Int<'ctx>,
    /// The tier stamped by `alloc_routing`, which pairs allocator with
    /// deallocator.
    strategy: HirAllocStrategy,
    /// Whether the data region must be zeroed after allocation.
    zero_data: bool,
    /// The user pointer of the buffer this allocation supersedes, when the
    /// realloc recogniser stamped one.
    supersedes: Option<Pointer<'ctx>>,
    /// What is known about how large the count can get — the input that decides
    /// whether the byte-size arithmetic keeps its overflow trap.
    bound: CountBound,
}

/// Allocate the `[ header | data ]` heap array for an already-lowered,
/// i64-widened, **positive** element `count` and return the user pointer past
/// the `[ capacity | length ]` header — except in the shared tier, whose handle
/// is the header's own address: the refcount header must sit right in front of
/// what a handle addresses, and `CastKind::SharedArrayPayload` steps from there
/// to the elements. Shared by [`malloc_array`] (which lowers
/// and guards the count first) and the dynamic `T[]` literal
/// (`aggregates::array::heap_array_init`, whose count is the constant element
/// count so it needs no runtime guard).
pub(in crate::hir_codegen) fn malloc_array_core<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: Int<'ctx>,
    strategy: HirAllocStrategy,
    zero_data: bool,
) -> Result<Value<'ctx>, CodegenError> {
    malloc_array_core_with(
        cg,
        ArrayAlloc {
            elem,
            count,
            strategy,
            zero_data,
            supersedes: None,
            // No HIR node here — the count is already a value, so there is no
            // proof to look up. A `T[]` literal's constant count folds ahead of
            // the bound; a spread / join total keeps its guard (`Unproven`).
            bound: CountBound::Unproven,
        },
    )
}

/// [`malloc_array_core`], plus the buffer this allocation **supersedes** when
/// sema stamped one ([`axle_hir::HirReallocSource`]). With a superseded buffer
/// the block is grown through `realloc`, which carries the old contents itself.
/// The recogniser deletes the explicit copy and free that would otherwise do
/// so, which is why honouring the field is not optional: ignore it and the new
/// buffer holds whatever the allocator last left there.
fn malloc_array_core_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    alloc: ArrayAlloc<'ctx, '_>,
) -> Result<Value<'ctx>, CodegenError> {
    let ArrayAlloc {
        elem,
        count,
        strategy,
        zero_data,
        supersedes,
        bound,
    } = alloc;
    // A buffer sema kept in the frame is not an allocation at all: no tier, no
    // allocator call, no release. Both refusals are drift from what sema stamps
    // for it, which never zeroes a plain scalar region or supersedes a buffer.
    if matches!(strategy, HirAllocStrategy::StackAlloca) {
        if zero_data || supersedes.is_some() {
            return Err(internal_err(msg::MALLOC_ARRAY_FRAME_SLOT_NEEDS_HEAP));
        }
        return frame_array(cg, elem, count);
    }
    // The tier's allocator/deallocator pairing and its `[cap|len]` header
    // prefix both come from the single `resolve_tier` table (CONV-001/005).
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
    // `total` is the exact byte request. The base holds the `i64` header, so the
    // claim is the allocators' guarantee, not the element's own alignment: the
    // proof is minted here, where the alignment is decided, and carried down.
    let align = ProvenAlignment::claim(ALLOCATION_ALIGN)?;
    let base = match supersedes {
        Some(old_user) => emit_buffer_realloc(cg, total, align, old_user)?,
        None => emit_buffer_alloc(cg, strategy, &ops, total, align)?,
    };
    // `zero_data` marks an owning-element array the scope-exit walk will visit:
    // `malloc` leaves the data uninitialised while the header writes `length`,
    // so a garbage pointer would be walked — zeroing nulls the slot and makes
    // the walk a no-op. `base` cannot be null (`emit_checked_alloc` aborts first).
    if zero_data {
        let zero = cg.types().int(IntBits::B8).const_zero();
        cg.memset_buffer(base, align.bytes(), zero, total)?;
    }
    let elements = write_array_header(cg, base, count)?;
    // A shared array's handle is its header, not its elements: the refcount
    // header must sit right in front of what the handle addresses, and
    // `CastKind::SharedArrayPayload` steps from there to the elements.
    let handle = match strategy {
        HirAllocStrategy::SharedAlloc => base,
        HirAllocStrategy::LibcMalloc
        | HirAllocStrategy::LibcCalloc
        | HirAllocStrategy::HugeAlloc
        | HirAllocStrategy::HugeCalloc => elements,
        HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => {
            return Err(internal_err(msg::MALLOC_ARRAY_UNEXPECTED_TIER));
        }
    };
    Ok(handle.into())
}

/// Grow the block behind `old_user` to `total` bytes, returning the new
/// **header base**.
///
/// The grow is one runtime call — `__axle_runtime_buffer_realloc`, which the
/// caller could not make itself: the buffer must be grown in place when it is
/// libc's and copied into a fresh block when it is one of the huge tier's
/// mappings, and which of the two it is depends on the platform and on the size
/// actually stored, not on the tier sema stamped. A bare `libc::realloc` aborts
/// on a mapping's base — `realloc(): invalid pointer` — which is the miscompile
/// this helper exists to make unrepresentable.
///
/// It owns the whole `[ header | data ]` block, so it takes the header base —
/// `old_user` walked back to `ARRAY_CAP_OFFSET` — and the header is rewritten
/// by the caller exactly as on the fresh path. The old contents come across,
/// which is the entire point: the recogniser deleted the copy on the strength
/// of it.
fn emit_buffer_realloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    total: Int<'ctx>,
    align: ProvenAlignment,
    old_user: Pointer<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    // The same walk-back `Free` / `FreeArray` use, so `realloc` gets the base
    // `free` would. Null is the exception: `old_user - ARRAY_HEADER_SIZE` is
    // corruption, and a first growth arrives null, so it passes through
    // unoffset via a `select` (`realloc(NULL, n)` is `malloc(n)`).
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

/// Allocate the raw `[ header | data ]` buffer for the sema-stamped
/// tier. `HugeAlloc` routes through `__axle_runtime_huge_alloc(i64)`
/// (freed by the matching `__axle_runtime_huge_free` / `munmap`);
/// `LibcMalloc` through the shared `malloc(i64)` choke point so the
/// module carries one `malloc` signature.
///
/// `malloc<T>(count)` is an uninitialised 1-arg heap allocation: only
/// the malloc-family tiers back it. [`resolve_tier`] supplies the huge
/// allocator symbol and rejects the storage-only tiers (stack / arena /
/// FFI); a calloc tier at this site is a sema/codegen drift,
/// refused with a typed error rather than collapsed to libc malloc —
/// which would mismatch the paired scope-exit free and silently corrupt
/// the heap (CONV-001).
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
            // The huge tier is only stamped for a constant total, so the byte
            // count is knowable and worth stating: loads through the buffer can
            // then be hoisted and vectorised.
            cg.emit_checked_alloc(
                huge,
                &CallArgs::new().and(total),
                align,
                total.zero_extended(),
            )
        }
        HirAllocStrategy::LibcMalloc => cg.emit_libc_malloc(total, align),
        // `Shared::wrap(malloc<T>(n))`. The shared allocator aborts on
        // out-of-memory rather than answer null, and hands back the payload
        // past its refcount header — where the array header is laid.
        HirAllocStrategy::SharedAlloc => {
            let shared = RuntimeCall::new(cg, ops.allocator)
                .arg(total)
                .build_basic(labels::LL_SHARED_ALLOC)?;
            Ok(downcast::expect_ptr(
                shared,
                "axle_shared_alloc returns a pointer",
            )?)
        }
        // The calloc tiers own a valid allocator but not for an uninitialised
        // `malloc<T>(n)`; the storage-only tiers were already refused by
        // `resolve_tier`. Both are sema drift here.
        HirAllocStrategy::LibcCalloc
        | HirAllocStrategy::HugeCalloc
        | HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => Err(internal_err(msg::MALLOC_ARRAY_UNEXPECTED_TIER)),
    }
}

/// Lay the `[ capacity | length ]` header out ahead of the user data
/// and return the user-visible pointer (`base + ARRAY_HEADER_SIZE`).
/// Both slots are addressed off that user pointer through the same
/// named offsets the free path and the bounds guard read — one
/// coordinate system, no raw byte literals. Capacity and length both
/// equal `count` for a fresh `malloc<T>(n)`.
pub(super) fn write_array_header<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base: Pointer<'ctx>,
    count: Int<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    // The forward half of the same coordinate system the header slots below
    // step back through: one width, named once, and the kernel carries the
    // obligation for both directions.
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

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
//! Sema rejects a non-integer count up front. A count of zero is a
//! valid empty allocation: the buffer always carries the
//! `[capacity|length]` header, so the real request is `header + 0`
//! bytes — never a platform-dependent `malloc(0)`. Only a **negative**
//! count is rejected by the runtime guard (`count >= 0`) below: it
//! underflows to a huge size on the unsigned-mul path inside LLVM, so
//! the guard turns "garbage allocation + eventual segfault on access"
//! into a clean abort at the offending call site.
//!
//! The guard is elided only when sema's
//! `axle_sema::hir_analyses::alloc_routing::decide_malloc_array` proves
//! the count is a non-negative literal (`>= 0`) and stamps
//! [`MallocRuntimeCheck::None`]. A negative literal or a dynamic
//! expression carries [`MallocRuntimeCheck::RequireNonNegative`], and
//! codegen emits the guard.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array::{
    attach_alloc_align, attach_dereferenceable, static_size_bytes,
};
use crate::hir_codegen::alloc::tier_resolver::{resolve_tier, TierOps};
use crate::hir_codegen::ctx::llvm_helpers;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr, expect_struct};
use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_HEADER_SIZE, ARRAY_LEN_OFFSET};
use axle_hir::{HirAllocStrategy, HirExpr, HirType, MallocRuntimeCheck};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::IntPredicate;

/// `malloc<T>(count)` — array allocation on the heap via the libc
/// `@malloc` declaration the single-element `HeapAlloc` path uses, so
/// the buffer survives the function that asked for it. Allocates the
/// `[ capacity | length ]` header plus `count * sizeof(T)` data bytes
/// and returns the pointer to element 0 (past the header).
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
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let count_raw = cg.lower_int(count)?;
    // Guard at the source width: after widening a negative count would
    // read as a huge positive value and slip past the `SLT 0` test.
    if matches!(runtime_check, MallocRuntimeCheck::RequireNonNegative) {
        emit_array_size_guard(cg, count_raw)?;
    }
    let count = widen_count_to_i64(cg, count_raw)?;
    malloc_array_core(cg, elem, count, strategy, zero_data)
}

/// Allocate the `[ header | data ]` heap array for an already-lowered,
/// i64-widened, **positive** element `count` and return the user pointer past
/// the `[ capacity | length ]` header. Shared by [`malloc_array`] (which lowers
/// and guards the count first) and the dynamic `T[]` literal
/// (`aggregates::array::heap_array_init`, whose count is the constant element
/// count so it needs no runtime guard).
pub(in crate::hir_codegen) fn malloc_array_core<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: IntValue<'ctx>,
    strategy: HirAllocStrategy,
    zero_data: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    // The tier's allocator/deallocator pairing and its `[cap|len]` header
    // prefix both come from the single `resolve_tier` table (CONV-001/005).
    let ops = resolve_tier(strategy)?;
    let total = array_total_bytes(cg, count, elem_ty, ops.header_size)?;
    // `total` is the exact byte request. The header is laid out by
    // hand below; alignment tracks the real element type.
    let base = emit_buffer_alloc(cg, strategy, &ops, total, elem_ty)?;
    // An owning-element array (sema-stamped `zero_data`) must have its data
    // zeroed: `malloc` leaves it uninitialised and the header writes
    // `length = count`, so the scope-exit per-element `RefcountDec` / dtor
    // walk would touch a garbage pointer in any slot never written. A zeroed
    // slot is null, making that walk a null-safe no-op (CONV-001: the
    // decision is `alloc_routing`'s, codegen only transcribes the flag). The
    // header bytes are zeroed too, then overwritten by `write_array_header`.
    if zero_data {
        let zero = cg.context.i8_type().const_zero();
        cg.ir().memset(base, 8, zero, total)?;
    }
    write_array_header(cg, base, count).map(Into::into)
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
/// FFI); a calloc / shared tier at this site is a sema/codegen drift,
/// refused with a typed error rather than collapsed to libc malloc —
/// which would mismatch the paired scope-exit free and silently corrupt
/// the heap (CONV-001).
fn emit_buffer_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strategy: HirAllocStrategy,
    ops: &TierOps,
    total: IntValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match strategy {
        HirAllocStrategy::HugeAlloc => {
            let i64_ty = cg.context.i64_type();
            let huge_ty = cg.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
            let huge = cg.declare_runtime_fn(ops.allocator, huge_ty)?;
            let site = cg.ir().call(huge, &[total.into()], labels::LL_MALLOC_ARR)?;
            // The huge buffer is a fresh, container-owned allocation
            // (`noalias` comes from the `__axle_runtime_huge_alloc` decl):
            // give the optimiser the element alignment, and — the huge tier
            // is only stamped for a constant total — the
            // `dereferenceable_or_null(N)` byte count, so loads through the
            // buffer can be hoisted / vectorised. Parity with the const
            // malloc/calloc array paths.
            attach_alloc_align(cg, site, elem_ty);
            if let Some(bytes) = total.get_zero_extended_constant() {
                attach_dereferenceable(cg, site, bytes);
            }
            Ok(expect_ptr(
                llvm_helpers::call_site_basic(site)
                    .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?,
                "huge-alloc runtime fn returns the buffer pointer",
            )?)
        }
        HirAllocStrategy::LibcMalloc => cg.emit_libc_malloc(total, elem_ty),
        // Calloc / shared tiers own a valid allocator but not for an
        // uninitialised `malloc<T>(n)`; the storage-only tiers were
        // already refused by `resolve_tier`. Both are sema drift here.
        HirAllocStrategy::LibcCalloc
        | HirAllocStrategy::HugeCalloc
        | HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => Err(internal_err(msg::MALLOC_ARRAY_UNEXPECTED_TIER)),
    }
}

/// Sign-extend a `malloc<T>(count)` count to the i64 width used for the
/// byte-size arithmetic and the `i64` header slots; a no-op when it is
/// already i64.
fn widen_count_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count: inkwell::values::IntValue<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    if count.get_type() == i64_ty {
        return Ok(count);
    }
    Ok(cg
        .mcg
        .builder
        .build_int_s_extend(count, i64_ty, labels::LL_ARR_COUNT_I64)?)
}

/// `header + count * sizeof(elem)`, as an i64 value, where `header` is
/// the tier's `[capacity|length]` prefix byte count (`resolve_tier`'s
/// `header_size`).
///
/// When both the count and the element storage size are statically
/// known the whole byte count folds to one literal: LLVM rejects
/// `mul` / `add` *constant expressions* in bitcode, so a const-count
/// allocation (the common stdlib case, e.g. the HashMap ctor's
/// `malloc<i8>(32)`) must not emit a constexpr. A dynamic count emits
/// real instructions — one operand is a runtime value, so nothing
/// folds to a constexpr.
pub(in crate::hir_codegen) fn array_total_bytes<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count: inkwell::values::IntValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    header: u64,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let elem_size = static_size_bytes(elem_ty);
    // A *constant* count reaching here is sema-proven non-negative
    // (a negative literal carries the runtime guard, which aborts
    // ahead of this), so reading it zero-extended is the correct
    // unsigned byte count — a zero count folds to the header size, a
    // valid empty buffer; `checked_mul`/`checked_add` abort on the
    // (unreachable) overflow rather than wrap.
    if let (Some(count_const), Some(sz)) = (count.get_zero_extended_constant(), elem_size) {
        let bytes = count_const
            .checked_mul(sz)
            .and_then(|data| data.checked_add(header))
            .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_SIZE_OVERFLOW))?;
        return Ok(i64_ty.const_int(bytes, false));
    }
    let size_v = match elem_size {
        Some(sz) => i64_ty.const_int(sz, false),
        None => elem_ty
            .size_of()
            .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_UNSIZED_ELEMENT))?,
    };
    emit_checked_total_bytes(cg, count, size_v, Some(header))
}

/// Dynamic-count byte size `count * sizeof(T) (+ header)`, computed with
/// the checked-arithmetic intrinsics (`@llvm.umul.with.overflow.i64` /
/// `@llvm.uadd.with.overflow.i64`) so a wrapping product aborts at the
/// call site instead of under-allocating. `header` is the prefix byte
/// count to add (`Some(ARRAY_HEADER_SIZE)` for the `[cap|len]`-prefixed
/// `malloc<T>(n)` buffer, `None` for a raw header-less data buffer).
///
/// `count` is the non-negative element count (the `count >= 0` guard
/// runs ahead of this, so its unsigned interpretation is its true
/// value) and `size_v` the element storage size. Without this guard a
/// large runtime
/// `count` wraps the i64 product to a small value, the buffer is sized
/// for that wrapped total while the header records the full `count`, and
/// every subsequent indexed write runs past the allocation — silent heap
/// corruption. The const-count path folds with `checked_mul`/`checked_add`
/// (above); this is its dynamic-count twin, shared by both heap-array
/// allocation paths so the overflow policy lives in one place.
pub(in crate::hir_codegen) fn emit_checked_total_bytes<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count: IntValue<'ctx>,
    size_v: IntValue<'ctx>,
    header: Option<u64>,
) -> Result<IntValue<'ctx>, CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;

    let i64_ty = cg.context.i64_type();
    let ovf_ty = cg
        .context
        .struct_type(&[i64_ty.into(), cg.context.bool_type().into()], false);
    let fn_ty = ovf_ty.fn_type(&[i64_ty.into(), i64_ty.into()], false);

    // product = count * sizeof(T), with the overflow bit.
    let umul = cg.declare_runtime_fn(labels::LL_UMUL_OVF_I64, fn_ty)?;
    let mul_site = cg.ir().call(
        umul,
        &[count.into(), size_v.into()],
        labels::LL_ARR_SIZE_MUL,
    )?;
    let mul_res = expect_struct(
        llvm_helpers::call_site_basic(mul_site)
            .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?,
        "umul.with.overflow.i64 returns a { i64, i1 } struct",
    )?;
    let product = expect_int(
        cg.mcg
            .builder
            .build_extract_value(mul_res, 0, labels::LL_ARR_SIZE_MUL_VAL)?,
        "product field 0 of the umul overflow struct is i64",
    )?;
    let mul_ovf = expect_int(
        cg.mcg
            .builder
            .build_extract_value(mul_res, 1, labels::LL_ARR_SIZE_MUL_OVF)?,
        "overflow field 1 of the umul struct is i1",
    )?;

    // total = product + header, with the overflow bit (header-less
    // buffers skip the add and trap on the multiply alone).
    let (total, bad) = match header {
        None => (product, mul_ovf),
        Some(hdr) => {
            let header_v = i64_ty.const_int(hdr, false);
            let uadd = cg.declare_runtime_fn(labels::LL_UADD_OVF_I64, fn_ty)?;
            let add_site = cg.ir().call(
                uadd,
                &[product.into(), header_v.into()],
                labels::LL_ARR_SIZE_ADD,
            )?;
            let add_res = expect_struct(
                llvm_helpers::call_site_basic(add_site)
                    .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?,
                "uadd.with.overflow.i64 returns a { i64, i1 } struct",
            )?;
            let total = expect_int(
                cg.mcg
                    .builder
                    .build_extract_value(add_res, 0, labels::LL_ARR_SIZE_ADD_VAL)?,
                "sum field 0 of the uadd overflow struct is i64",
            )?;
            let add_ovf = expect_int(
                cg.mcg
                    .builder
                    .build_extract_value(add_res, 1, labels::LL_ARR_SIZE_ADD_OVF)?,
                "overflow field 1 of the uadd struct is i1",
            )?;
            // Abort if either step overflowed: an under-sized buffer is a
            // heap-corruption primitive, so it must trap, not wrap.
            let bad = cg.ir().or(mul_ovf, add_ovf, labels::LL_ARR_SIZE_OVF_OR)?;
            (total, bad)
        }
    };
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_ARR_SIZE_OVF_PANIC,
        labels::LL_ARR_SIZE_OVF_OK,
        labels::LL_ARR_SIZE_OVF_ABORT,
        axle_common::abi::ARRAY_ALLOC_SIZE_OVERFLOW_MSG,
    )?;
    Ok(total)
}

/// Lay the `[ capacity | length ]` header out ahead of the user data
/// and return the user-visible pointer (`base + ARRAY_HEADER_SIZE`).
/// Both slots are addressed off that user pointer through the same
/// named offsets the free path and the bounds guard read — one
/// coordinate system, no raw byte literals. Capacity and length both
/// equal `count` for a fresh `malloc<T>(n)` (no spare capacity today).
fn write_array_header<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base: PointerValue<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let header = cg.context.i64_type().const_int(ARRAY_HEADER_SIZE, false);
    // SAFETY: `base` is the result of `build_array_malloc`, a valid
    // non-null pointer to an allocation of `ARRAY_HEADER_SIZE + data`
    // bytes, so offsetting by `ARRAY_HEADER_SIZE` lands one-past the
    // header (the user element-0). inkwell's `build_gep` is `unsafe`
    // only as an API boundary — LLVM GEP computes an address without
    // dereferencing, so no memory is touched here.
    let user = unsafe {
        cg.mcg.builder.build_gep(
            cg.context.i8_type(),
            base,
            &[header],
            labels::LL_ARR_HDR_USER_GEP,
        )?
    };
    let cap_slot = header_slot(cg, user, ARRAY_CAP_OFFSET, labels::LL_ARR_HDR_CAP_GEP)?;
    cg.ir().store(cap_slot, count)?;
    let len_slot = header_slot(cg, user, ARRAY_LEN_OFFSET, labels::LL_ARR_HDR_LEN_GEP)?;
    cg.ir().store(len_slot, count)?;
    Ok(user)
}

/// GEP to the header slot `offset` bytes from the user-visible
/// pointer. The single place dynamic-array header arithmetic lives,
/// driven by the `ARRAY_*_OFFSET` constants — shared by the allocation
/// (header write), the free paths, and the dynamic bounds guard.
pub(in crate::hir_codegen) fn header_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
    offset: i64,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let off = cg.context.i64_type().const_int(offset as u64, true);
    // SAFETY: `user_ptr` is the user element-0 pointer of a buffer that
    // always carries the `ARRAY_HEADER_SIZE`-byte header, so the in-range
    // `ARRAY_*_OFFSET` (a small negative, into the header) and forward
    // element offsets stay within the allocation. `build_gep` is `unsafe`
    // only as an inkwell API boundary — it emits a non-dereferencing
    // address computation.
    Ok(unsafe {
        cg.mcg
            .builder
            .build_gep(cg.context.i8_type(), user_ptr, &[off], label)?
    })
}

/// Recover the libc allocation base of a dynamic-array buffer from its
/// user-visible pointer: the capacity slot at `ARRAY_CAP_OFFSET` is the
/// start of the allocation. Used by the `Free` / `FreeArray` lowerings.
pub(in crate::hir_codegen) fn dynamic_array_alloc_base<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    header_slot(cg, user_ptr, ARRAY_CAP_OFFSET, labels::LL_ARR_HDR_BASE_GEP)
}

/// Emit `if (count < 0) { axle_panic_msg(...); unreachable; }` and
/// leave the builder positioned in the `ok` continuation block so the
/// caller can keep emitting the malloc.
///
/// A zero count is *not* rejected: it is a valid empty allocation
/// (`header + 0` bytes, a header-only buffer). Only a negative count
/// traps — it underflows the unsigned byte-size product to a huge
/// value.
///
/// The shared `emit_runtime_guard` helper owns the panic_bb /
/// ok_bb / cond_branch / position_at_end dance — this site only
/// builds the `count < 0` condition.
fn emit_array_size_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count_v: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;

    let zero = count_v.get_type().const_zero();
    let bad = cg
        .ir()
        .int_compare(IntPredicate::SLT, count_v, zero, labels::LL_ARR_SIZE_CMP)?;
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_ARR_SIZE_PANIC,
        labels::LL_ARR_SIZE_OK,
        labels::LL_ARR_SIZE_ABORT,
        axle_common::abi::ARRAY_ALLOC_COUNT_NEGATIVE_MSG,
    )
}

//! `[a, b, c]` literals + `T[count]` / `T[count](value)` constructors.
//!
//! Two emission shapes:
//!
//! * `[a, b, c]` (HIR `ArrayInit`) — alloca on the stack, populate
//!   slot by slot, load as a basic value.
//! * `T[count](value)` (HIR `ArrayRepeat`) — heap-allocate via
//!   `build_array_malloc` and keep the buffer pointer as the SSA
//!   result. The fill phase then dispatches between a single
//!   `llvm.memset` intrinsic (when `value` is a byte-replicable
//!   constant) and an open-coded element loop (everything else).

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;
use inkwell::IntPredicate;

pub(in crate::hir_codegen) fn array_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(array_ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, labels::LL_ARRAY_ALLOCA)?;

    let arr_ty = llvm_ty.into_array_type();
    let elem_hir = array_element_hir(array_ty);
    let i32_ty = cg.context.i32_type();
    for (i, e) in elements.iter().enumerate() {
        let v_raw = cg.lower_expr(e)?;
        let v = match elem_hir {
            Some(et) => super::super::array_storage::widen_to_storage(cg, v_raw, et)?,
            None => v_raw,
        };
        let idx0 = i32_ty.const_int(0, false);
        let idx_i = i32_ty.const_int(i as u64, false);
        let gep = unsafe {
            cg.mcg.builder.build_in_bounds_gep(
                arr_ty.as_basic_type_enum(),
                alloca,
                &[idx0, idx_i],
                &labels::ll_array_elem(i),
            )?
        };
        cg.mcg.builder.build_store(gep, v)?;
    }
    cg.mcg
        .builder
        .build_load(llvm_ty, alloca, labels::LL_ARR_LOAD)
        .map_err(Into::into)
}

/// Pull the HIR element type out of an `Array` so callers can ask
/// the storage helpers whether it needs widening. Non-array types
/// (the caller hit `array_init` through an unusual path) return
/// `None` and the caller stores the value as-is.
fn array_element_hir(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array { elem, .. } => Some(elem),
        _ => None,
    }
}

/// `T[count]` / `T[count](value)` lowering. The parser normalised the
/// surface form so we always have a concrete `value` expression
/// alongside the count. The result is `HeapOwned<T>` so large arrays
/// (`boolean[2_000_000]`) live on the heap rather than burning the
/// caller's stack frame; sema already enforced the count is a
/// non-negative integer literal, so the runtime just has to malloc,
/// fill, and hand back the heap pointer.
///
/// `uninit_ok = true` is set by the sema `uninit_alloc` transform
/// when the array is provably overwritten in full immediately after
/// creation (the canonical `let arr = T[N]; for (i of 0..N) arr[i] = …;`
/// shape). In that case we drop the zero-fill entirely and emit
/// `malloc` — the user's loop is the real initialiser, the calloc
/// `memset(0)` would be wasted bandwidth (40 Mo per `i32[10_000_000]`).
pub(in crate::hir_codegen) fn array_repeat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    count: &HirExpr,
    uninit_ok: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&value.ty)?;
    let count_v = cg.lower_expr(count)?.into_int_value();
    // Lower the fill value once and decide between three emission
    // paths depending on its bit pattern:
    //
    //   - all-zero bytes  → `calloc(count, sizeof(elem))` when
    //     `count` and `sizeof(elem)` are statically known. One
    //     libc call replaces malloc + memset and skips zero-fill
    //     entirely on calloc-from-mmap pages.
    //   - byte-replicable → `malloc(N) + memset(buf, byte, N)`,
    //     same as the previous fast path.
    //   - non-replicable  → `malloc(N) + open-coded loop store`.
    //
    // The `uninit_ok` short-circuit kicks in before any of those:
    // sema certified that no read of the buffer can observe the
    // initial bit pattern, so we skip both the zero-fill and the
    // open-coded loop and return the raw malloc'd pointer.
    let v_raw = cg.lower_expr(value)?;
    let v = super::super::array_storage::widen_to_storage(cg, v_raw, &value.ty)?;
    if uninit_ok {
        let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v)?;
        return Ok(buffer.into());
    }
    let fill_byte = byte_replicable_fill_byte(cg, v);
    let is_zero_fill = fill_byte
        .and_then(|b| b.get_zero_extended_constant())
        .map(|b| b == 0)
        .unwrap_or(false);
    // Stack-allocation fast path: byte-replicable fills under
    // `STACK_ALLOC_BYTES_THRESHOLD` skip the heap entirely. An entry-
    // block alloca + `@llvm.memset` is faster than `@calloc` /
    // `@malloc` + `@llvm.memset` because:
    //   - no syscall (mmap / sbrk in libc),
    //   - no page fault on first touch (stack pages are pre-faulted
    //     by the program loader / earlier frames),
    //   - the alloca lives in the entry block so LLVM's `mem2reg` /
    //     `sroa` can promote individual slots to registers when the
    //     access pattern is small and predictable.
    // Skipped on non-zero replicable fills + small enough sizes —
    // the codegen for those was already going through libc calloc/
    // malloc anyway, and the threshold keeps the stack frame growth
    // bounded so this never starves a recursive caller.
    if let Some(byte) = fill_byte {
        if let Some(buffer) =
            try_stack_alloc_buffer(cg, elem_storage_ty, count_v, byte, is_zero_fill)?
        {
            return Ok(buffer.into());
        }
    }
    if is_zero_fill {
        if let Some(buffer) = try_calloc_buffer(cg, elem_storage_ty, count_v)? {
            return Ok(buffer.into());
        }
    }
    let buffer = malloc_array_buffer(cg, elem_storage_ty, count_v)?;
    fill_heap_buffer_with(cg, buffer, elem_storage_ty, count_v, v, fill_byte)?;
    Ok(buffer.into())
}

/// Stack-allocation budget for `T[N](v)` zero-fill / byte-replicable
/// arrays. 32 KiB is comfortably below every supported target's
/// default stack (Windows 1 MiB, Linux 8 MiB) even after several
/// nested frames. Above this we fall through to the heap path.
const STACK_ALLOC_BYTES_THRESHOLD: u64 = 32 * 1024;

/// Stack-allocation fast path: when `count` and `sizeof(elem)` are
/// statically known and their product is ≤ `STACK_ALLOC_BYTES_THRESHOLD`,
/// allocate the buffer via an entry-block `alloca [N x T]` and fill
/// it with one `@llvm.memset` of the byte-replicable `fill`.
/// Returns `None` for dynamic counts, oversize requests, or non-
/// byte-replicable fills (caller takes the heap path).
fn try_stack_alloc_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count_v: inkwell::values::IntValue<'ctx>,
    fill: inkwell::values::IntValue<'ctx>,
    is_zero_fill: bool,
) -> Result<Option<inkwell::values::PointerValue<'ctx>>, CodegenError> {
    let count_const = match count_v.get_zero_extended_constant() {
        Some(c) => c,
        None => return Ok(None),
    };
    let elem_size = match static_size_bytes(elem_ty) {
        Some(s) => s,
        None => return Ok(None),
    };
    let total = match elem_size.checked_mul(count_const) {
        Some(t) if t <= STACK_ALLOC_BYTES_THRESHOLD => t,
        _ => return Ok(None),
    };
    // Build `[N x T]` and reserve it in the function's entry block —
    // sharing the alloca placement convention used by every other
    // entry-block alloca in codegen. Promoting later allocas to the
    // entry block keeps LLVM's `mem2reg` / `sroa` pass happy.
    let arr_ty = elem_ty.array_type(count_const as u32);
    let alloca = cg.build_entry_alloca(arr_ty.into(), labels::LL_ARRAY_ALLOCA)?;

    // memset the buffer in one shot. `is_zero_fill` lets LLVM emit a
    // shorter sequence (the `0` immediate is folded into the
    // intrinsic), but the fill-byte path is taken for non-zero
    // replicable values too (e.g. `i32[4](-1)` widens to byte
    // 0xFF).
    let i64_ty = cg.context.i64_type();
    let len_const = i64_ty.const_int(total, false);
    let alignment = elem_size.clamp(1, 16) as u32;
    if is_zero_fill {
        cg.mcg
            .builder
            .build_memset(alloca, alignment, fill, len_const)?;
    } else {
        // `build_memset` accepts any i8 fill value — the typed
        // `fill` we got from the caller is already at the LLVM type
        // it computed (i8 for byte-replicable patterns).
        cg.mcg
            .builder
            .build_memset(alloca, alignment, fill, len_const)?;
    }
    Ok(Some(alloca))
}

/// Try the `calloc` fast path: when both `count_v` and
/// `sizeof(elem_ty)` are constants, allocate via
/// `calloc(count, size)` instead of `malloc(N) + memset(0)`.
/// Returns `None` if either is dynamic (caller falls back to the
/// generic malloc path).
fn try_calloc_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count_v: inkwell::values::IntValue<'ctx>,
) -> Result<Option<inkwell::values::PointerValue<'ctx>>, CodegenError> {
    let count_const = match count_v.get_zero_extended_constant() {
        Some(c) => c,
        None => return Ok(None),
    };
    let elem_size = match static_size_bytes(elem_ty) {
        Some(s) => s,
        None => return Ok(None),
    };
    // `calloc` on x86_64-pc-windows-msvc takes two `size_t` (i64)
    // arguments. Use i64 to match libc's signature exactly.
    let i64_ty = cg.context.i64_type();
    let nmemb = i64_ty.const_int(count_const, false);
    let size = i64_ty.const_int(elem_size, false);
    let calloc_ty = cg
        .opaque_ptr_type()
        .fn_type(&[i64_ty.into(), i64_ty.into()], false);
    let total_bytes = count_const.saturating_mul(elem_size);
    // Route through the huge-page allocator for large allocations:
    // `__axle_runtime_huge_calloc(nmemb, size)` returns a
    // page-aligned, THP-promoted region on Linux and falls through
    // to libc calloc on other targets / below threshold.
    let (callee_sym, callee_fn) = if should_use_huge_allocator(total_bytes) {
        let fn_ty = cg
            .opaque_ptr_type()
            .fn_type(&[i64_ty.into(), i64_ty.into()], false);
        (
            axle_common::abi::symbol::HUGE_CALLOC,
            cg.declare_runtime_fn(axle_common::abi::symbol::HUGE_CALLOC, fn_ty),
        )
    } else {
        (
            axle_common::abi::symbol::CALLOC,
            cg.declare_runtime_fn(axle_common::abi::symbol::CALLOC, calloc_ty),
        )
    };
    let _ = callee_sym;
    let site = cg.mcg.builder.build_call(
        callee_fn,
        &[nmemb.into(), size.into()],
        labels::LL_MALLOC_ARR,
    )?;
    attach_alloc_align(cg, site, elem_ty);
    let ptr = super::super::ctx::llvm_helpers::call_site_basic(site)
        .ok_or_else(|| internal_err(msg::CALLOC_RETURNED_NO_VALUE))?
        .into_pointer_value();
    Ok(Some(ptr))
}

/// Attach `align(N)` on the return value of a malloc/calloc call so
/// LLVM's loads/stores through the buffer pointer get the natural
/// element alignment. libc allocators on x86-64 guarantee at least
/// `alignof(max_align_t)` (16 bytes); we cap at 16 because higher
/// values would be unsound for over-aligned types we don't support.
/// The element-type alignment is taken as `min(elem_size, 16)` —
/// matches what clang attaches when lowering `malloc(sizeof(T) * N)`.
fn attach_alloc_align<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    site: inkwell::values::CallSiteValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
) {
    let elem_size = static_size_bytes(elem_ty).unwrap_or(1);
    let alignment = elem_size.clamp(1, 16);
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id("align");
    let attr = cg.context.create_enum_attribute(kind, alignment);
    site.add_attribute(inkwell::attributes::AttributeLoc::Return, attr);
}

/// Attach `dereferenceable_or_null(N)` on a malloc/calloc return so
/// LLVM knows the resulting pointer either points at `N` valid bytes
/// or is null (the libc OOM contract). Lets the optimiser hoist
/// loads, drop redundant null checks, and feed pointer-aware passes
/// like `MemorySSA`. clang attaches this for every `malloc(N)` /
/// `calloc(n, s)` call where `N` is statically known. Inkwell's
/// declared-fn-level `noalias` already propagates per call site, so
/// only the size attribute is left to stamp here.
fn attach_dereferenceable<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    site: inkwell::values::CallSiteValue<'ctx>,
    bytes: u64,
) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id("dereferenceable_or_null");
    let attr = cg.context.create_enum_attribute(kind, bytes);
    site.add_attribute(inkwell::attributes::AttributeLoc::Return, attr);
}

/// `true` when the statically-known allocation size in bytes is
/// large enough to route through the `__axle_runtime_huge_*`
/// allocator instead of plain libc malloc/calloc. Below this
/// threshold mmap's 2 MiB rounding inflates small allocations more
/// than the page-fault savings recoup.
fn should_use_huge_allocator(total_bytes: u64) -> bool {
    total_bytes >= axle_common::abi::symbol::HUGE_PAGE_MIN_BYTES
}

/// Allocate a heap buffer big enough for `count * sizeof(elem_ty)`.
///
/// Inkwell's `build_array_malloc` always emits the
/// `getelementptr null` size-of trick:
///
/// ```text
/// malloc(i32 mul (i32 ptrtoint (ptr getelementptr (T, ptr null, i32 1) to i32),
///                  i32 <count>))
/// ```
///
/// LLVM-O2 const-folds it but at -O0 the constant-expression survives
/// in the binary. When both `count_v` and `sizeof(elem_ty)` are
/// already constants (the common case — `i32[1024]`,
/// `boolean[2500]`, …), compute the byte count on the Rust side and
/// call `malloc(i32 N)` directly. Falls back to inkwell's helper for
/// dynamic counts.
fn malloc_array_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count_v: inkwell::values::IntValue<'ctx>,
) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
    if let (Some(count_const), Some(elem_size_const)) = (
        count_v.get_zero_extended_constant(),
        static_size_bytes(elem_ty),
    ) {
        // `u64::checked_mul` guards against `count * sizeof` exceeding
        // `u64::MAX`. Sema rejects negative / non-literal counts; on
        // overflow fall through to the dynamic emission path and let
        // LLVM materialise the size expression.
        if let Some(total) = elem_size_const.checked_mul(count_const) {
            // Route through `__axle_runtime_huge_alloc(size: i64)`
            // for large allocations (>= 2 MiB on Linux): the runtime
            // calls `mmap(MAP_ANONYMOUS) + madvise(MADV_HUGEPAGE)`,
            // returning a 2 MiB-aligned region the kernel actually
            // promotes to huge pages. Below the threshold (or on
            // non-Linux) the runtime falls through to libc `malloc`,
            // matching the previous behaviour. The signature uses
            // i64 for size since the runtime takes `usize` —
            // matches every target Axle currently emits.
            if should_use_huge_allocator(total) {
                let i64_ty = cg.context.i64_type();
                let size_const = i64_ty.const_int(total, false);
                let huge_ty = cg.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
                let huge = cg.declare_runtime_fn(axle_common::abi::symbol::HUGE_ALLOC, huge_ty);
                let site =
                    cg.mcg
                        .builder
                        .build_call(huge, &[size_const.into()], labels::LL_MALLOC_ARR)?;
                attach_alloc_align(cg, site, elem_ty);
                attach_dereferenceable(cg, site, total);
                let ptr = super::super::ctx::llvm_helpers::call_site_basic(site)
                    .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?
                    .into_pointer_value();
                return Ok(ptr);
            }
            if total <= u32::MAX as u64 {
                // Small-allocation fast path: the runtime `malloc`
                // extern takes an `i32` size argument.
                let i32_ty = cg.context.i32_type();
                let size_const = i32_ty.const_int(total, false);
                let malloc_ty = cg.opaque_ptr_type().fn_type(&[i32_ty.into()], false);
                let malloc = cg.declare_runtime_fn(axle_common::abi::symbol::MALLOC, malloc_ty);
                let site = cg.mcg.builder.build_call(
                    malloc,
                    &[size_const.into()],
                    labels::LL_MALLOC_ARR,
                )?;
                attach_alloc_align(cg, site, elem_ty);
                attach_dereferenceable(cg, site, total);
                let ptr = super::super::ctx::llvm_helpers::call_site_basic(site)
                    .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?
                    .into_pointer_value();
                return Ok(ptr);
            }
        }
    }
    // Dynamic-count fallback: keep the original inkwell shape (the
    // GEP-null sizeof trick) — LLVM-O2 const-folds it.
    Ok(cg
        .mcg
        .builder
        .build_array_malloc(elem_ty, count_v, labels::LL_MALLOC_ARR)?)
}

/// Static `sizeof(elem_ty)` in bytes for primitive element types.
/// Structs / arrays / vectors aren't covered (their layout depends
/// on the data layout's alignment rules) — the dynamic fallback
/// path handles them.
///
/// Target is `x86_64-pc-windows-msvc` (64-bit), so pointer → 8 bytes.
/// Adding new targets later means refining this table.
fn static_size_bytes(elem_ty: inkwell::types::BasicTypeEnum<'_>) -> Option<u64> {
    use inkwell::types::BasicTypeEnum::*;
    match elem_ty {
        IntType(t) => {
            // Round up to whole bytes — `i1` storage is 1 byte, not
            // a fraction. Mirrors LLVM's storage-size convention.
            let bits = t.get_bit_width();
            Some(bits.div_ceil(8) as u64)
        }
        FloatType(t) => {
            // FloatType has no `get_bit_width`; classify by the type
            // kind. inkwell exposes `print_to_string` only via
            // Display, but the four backing widths cover every
            // float Axle uses today.
            let s = t.print_to_string().to_string();
            match s.as_str() {
                "half" => Some(2),
                "float" => Some(4),
                "double" => Some(8),
                "fp128" | "x86_fp80" | "ppc_fp128" => None,
                _ => None,
            }
        }
        PointerType(_) => Some(8), // 64-bit target
        ArrayType(_) | StructType(_) | VectorType(_) | ScalableVectorType(_) => None,
    }
}

/// Walk a freshly-malloc'd `count`-element heap buffer and store
/// `value` into every slot. The fast path emits a single
/// `llvm.memset.p0.i*` intrinsic when `value` is a byte-replicable
/// constant — covers `i32[N] = i32[N]` (zeros), `boolean[N] = boolean[N]`
/// (false bytes), `boolean[N](true)` (0x01 bytes), pointer arrays
/// initialised to `null`, etc. LLVM's backend lowers `memset` to
/// `rep stosb` / SIMD stores, which is orders of magnitude faster
/// than an open-coded element loop at -O0 and what the
/// `loop-idiom-recognize` pass would do at -O3 anyway.
///
/// The fallback path (non-replicable fill values, e.g.
/// `i32[N](read_random())`) keeps the original loop emission. The
/// loop counter takes its width from `count` so a 64-bit count
/// drives a 64-bit induction variable.
/// Fill `buffer` with the already-lowered (and storage-widened)
/// `value`. The caller has computed the byte-replicable byte (if
/// any) so we don't classify twice.
fn fill_heap_buffer_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: inkwell::values::PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
    fill_byte: Option<inkwell::values::IntValue<'ctx>>,
) -> Result<(), CodegenError> {
    if let Some(byte) = fill_byte {
        return emit_memset_fill(cg, buffer, elem_ty, count, byte);
    }
    emit_loop_fill(cg, buffer, elem_ty, count, v)
}

/// Lower the fast path — a single `llvm.memset` intrinsic call that
/// stamps `byte` across `count * sizeof(elem_ty)` bytes starting at
/// `buffer`. Returns the same shape as the loop fallback: the
/// builder is positioned at a fresh continuation block once the
/// fill is done, so the caller can keep emitting downstream IR
/// against `buffer`.
fn emit_memset_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: inkwell::values::PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
    byte: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let elem_size = elem_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_UNSIZED_ELEMENT))?;
    let i64_ty = elem_size.get_type();

    // Constant-fold `count * sizeof(elem)` at emission time when
    // both operands are compile-time constants. inkwell's
    // `size_of()` returns a `ptrtoint sizeof` constexpr, so naive
    // emission produces
    //   `mul (i64 ptrtoint (ptr getelementptr (i8, null, i32 1) to i64),
    //        i64 N)`
    // which LLVM eventually folds — but pollutes the IR at every
    // opt level below -O1 and bloats compile time. Emit `i64 N`
    // directly when count is a literal and the elem is a known-
    // scalar type whose byte width we can resolve at codegen time.
    if let (Some(c), Some(s)) = (
        count.get_zero_extended_constant(),
        scalar_byte_size(elem_ty),
    ) {
        let total = i64_ty.const_int(c.saturating_mul(s), false);
        cg.mcg.builder.build_memset(buffer, 1, byte, total)?;
        return Ok(());
    }

    // `elem_ty.size_of()` returns an `i64` constant. Bring `count`
    // up to that width so `build_int_mul` doesn't trip on
    // mismatched widths. `build_int_z_extend_or_bit_cast` is the
    // no-op when the widths already match.
    let count_i64 = cg.mcg.builder.build_int_z_extend_or_bit_cast(
        count,
        i64_ty,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let total_bytes =
        cg.mcg
            .builder
            .build_int_mul(count_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    // `build_memset(dest, align, val, size)` lowers to
    // `@llvm.memset.p0.iN(ptr, i8 val, iN size, i1 isvolatile)`.
    // Alignment 1 is conservative; LLVM widens the access to the
    // natural alignment when it can prove `buffer` was malloc'd.
    cg.mcg.builder.build_memset(buffer, 1, byte, total_bytes)?;
    Ok(())
}

/// Concrete byte size of a primitive LLVM type, when known at codegen
/// time without going through the `ptrtoint sizeof` constexpr.
/// Returns `None` for aggregates / pointers / vector types whose
/// layout is data-layout dependent and best left to the LLVM optimiser.
///
/// Shared with `loops::idiom::compute_byte_extent` so the for-of-range
/// memset path also folds `count * sizeof(elem)` to a literal when both
/// are statically known. Without this, every memset emits the
/// `mul (i64 ptrtoint (...))` constexpr that LLVM only fully resolves
/// past the early simplification passes.
pub(in crate::hir_codegen) fn scalar_byte_size(
    ty: inkwell::types::BasicTypeEnum<'_>,
) -> Option<u64> {
    use inkwell::types::BasicTypeEnum;
    match ty {
        BasicTypeEnum::IntType(it) => {
            // LLVM stores `iN` in `(N + 7) / 8` bytes, padded up to
            // the next power of two for store width. Match LLVM's
            // standard alloc-size rounding.
            let bits = it.get_bit_width();
            Some(match bits {
                1 | 8 => 1,
                16 => 2,
                32 => 4,
                64 => 8,
                _ => return None,
            })
        }
        BasicTypeEnum::FloatType(ft) => {
            // inkwell 0.9 doesn't expose `get_bit_width` on FloatType;
            // identify via context-equality with the canonical f32/f64.
            let ctx_ref = ft.get_context();
            if ft == ctx_ref.f32_type() {
                Some(4)
            } else if ft == ctx_ref.f64_type() {
                Some(8)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Fallback: open-coded fill loop for values that aren't a single
/// byte pattern (e.g. an `i32` literal whose top bytes differ from
/// its low byte). Same shape as the original implementation.
fn emit_loop_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: inkwell::values::PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    let counter_ty = count.get_type();
    let zero = counter_ty.const_int(0, false);
    let one = counter_ty.const_int(1, false);

    let function = cg
        .mcg
        .builder
        .get_insert_block()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_NO_INSERT_BLOCK))?
        .get_parent()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_DETACHED_BLOCK))?;
    let cond_bb = cg
        .context
        .append_basic_block(function, labels::LL_ARR_FILL_COND);
    let body_bb = cg
        .context
        .append_basic_block(function, labels::LL_ARR_FILL_BODY);
    let exit_bb = cg
        .context
        .append_basic_block(function, labels::LL_ARR_FILL_EXIT);

    let counter = cg.build_entry_alloca(counter_ty.into(), labels::LL_ARR_FILL_I)?;
    cg.mcg.builder.build_store(counter, zero)?;
    cg.mcg.builder.build_unconditional_branch(cond_bb)?;

    cg.mcg.builder.position_at_end(cond_bb);
    let cur = cg
        .mcg
        .builder
        .build_load(counter_ty, counter, labels::LL_ARR_FILL_CUR)?
        .into_int_value();
    let cmp =
        cg.mcg
            .builder
            .build_int_compare(IntPredicate::ULT, cur, count, labels::LL_ARR_FILL_CMP)?;
    cg.mcg
        .builder
        .build_conditional_branch(cmp, body_bb, exit_bb)?;

    cg.mcg.builder.position_at_end(body_bb);
    let gep = unsafe {
        cg.mcg
            .builder
            .build_in_bounds_gep(elem_ty, buffer, &[cur], labels::LL_ARR_FILL_GEP)?
    };
    cg.mcg.builder.build_store(gep, v)?;
    let next = cg
        .mcg
        .builder
        .build_int_add(cur, one, labels::LL_ARR_FILL_NEXT)?;
    cg.mcg.builder.build_store(counter, next)?;
    cg.mcg.builder.build_unconditional_branch(cond_bb)?;

    cg.mcg.builder.position_at_end(exit_bb);
    Ok(())
}

/// If `value` is a constant integer / pointer whose bit pattern is
/// the same byte repeated across its full width, return that byte
/// as an `i8` constant ready for `build_memset`. Returns `None` for
/// non-constants, floats, or constants whose bytes differ.
///
/// Exhaustive test cases: all-zeros (any width), all-ones (i8 0xFF,
/// i32 0xFFFFFFFF, …), `i8 0x42`. Excluded: `i32 0x12345678`
/// (bytes differ), float zero (we don't bit-cast through float
/// representation here — `build_memset` requires an i8 argument
/// and the fast path falls back to the loop, which is harmless).
fn byte_replicable_fill_byte<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
) -> Option<inkwell::values::IntValue<'ctx>> {
    let int_val = match value {
        BasicValueEnum::IntValue(iv) => iv,
        BasicValueEnum::PointerValue(pv) if pv.is_null() => {
            return Some(cg.context.i8_type().const_zero());
        }
        _ => return None,
    };
    if !int_val.is_const() {
        return None;
    }
    let raw = int_val.get_zero_extended_constant()?;
    let width = int_val.get_type().get_bit_width();
    if width == 0 || width > 64 {
        return None;
    }
    let lowest_byte = raw & 0xFF;
    let bytes = (width / 8).max(1);
    // Reconstruct the value from the lowest byte tiled `bytes`
    // times — if that matches `raw` (masked to `width` bits), the
    // bit pattern is byte-replicable.
    let mut tiled: u64 = 0;
    for i in 0..bytes {
        tiled |= lowest_byte << (i * 8);
    }
    let mask: u64 = if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    };
    if (raw & mask) == (tiled & mask) {
        Some(cg.context.i8_type().const_int(lowest_byte, false))
    } else {
        None
    }
}

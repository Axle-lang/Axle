//! Heap-/stack-buffer allocation for `T[N](v)`.
//!
//! Four entry points with progressive fall-through:
//!
//! * `try_stack_alloc_buffer` — entry-block `alloca [N x T]` when
//!   total size ≤ 32 KiB and the fill byte is byte-replicable.
//! * `try_calloc_buffer` — `calloc(count, size)` (or
//!   `__axle_runtime_huge_calloc` when sema stamped the huge tier) for
//!   a constant `count` and `sizeof(elem)`.
//! * `malloc_array_buffer` — generic `malloc` / huge-alloc fallback
//!   with const-folded size when possible.
//!
//! The huge-vs-libc choice is the sema-stamped [`HugeChoice`] threaded
//! in by the caller, never re-derived here from a recomputed size — the
//! scope-exit free is selected on the same stamped tier, so a divergent
//! local decision would risk a deallocator mismatch (CONV-001).

use inkwell::types::{BasicType, StructType};
use inkwell::values::{CallSiteValue, IntValue, PointerValue};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

use crate::hir_codegen::ctx::llvm_helpers;
use axle_codegen_kernel::expect_ptr;
use axle_common::limits::STACK_ALLOC_BYTES_MAX;

/// Which allocator tier a heap buffer is routed to. The choice is
/// taken from the sema-stamped [`axle_hir::HirAllocStrategy`] variant
/// (`Huge*` ⇒ [`HugeChoice::Huge`], `Libc*` ⇒ [`HugeChoice::Libc`]),
/// never re-derived from a locally recomputed `count * sizeof` product:
/// the scope-exit free sema pairs (`__axle_runtime_huge_free` vs
/// `libc::free`) is selected on the very same stamped variant, so
/// allocating on a tier codegen picked independently would risk a
/// deallocator mismatch — silent heap corruption (CONV-001).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HugeChoice {
    /// `__axle_runtime_huge_*` (mmap + THP on Linux, freed by `munmap`).
    Huge,
    /// libc `malloc` / `calloc` (freed by `libc::free`).
    Libc,
}

/// Stack-allocation fast path: when `count` and `sizeof(elem)` are
/// statically known and their product is ≤ `STACK_ALLOC_BYTES_MAX`,
/// allocate the buffer via an entry-block `alloca [N x T]` and fill
/// it with one `@llvm.memset` of the byte-replicable `fill`.
/// Returns `None` for dynamic counts, oversize requests, or non-
/// byte-replicable fills (caller takes the heap path).
pub(super) fn try_stack_alloc_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count_v: IntValue<'ctx>,
    fill: IntValue<'ctx>,
    is_zero_fill: bool,
) -> Result<Option<PointerValue<'ctx>>, CodegenError> {
    let count_const = match count_v.get_zero_extended_constant() {
        Some(c) => c,
        None => return Ok(None),
    };
    let elem_size = match static_size_bytes(elem_ty) {
        Some(s) => s,
        None => return Ok(None),
    };
    let total = match elem_size.checked_mul(count_const) {
        Some(t) if t <= STACK_ALLOC_BYTES_MAX => t,
        _ => return Ok(None),
    };
    // Build `[N x T]` and reserve it in the function's entry block —
    // sharing the alloca placement convention used by every other
    // entry-block alloca in codegen. Promoting later allocas to the
    // entry block keeps LLVM's `mem2reg` / `sroa` pass happy.
    // `total <= STACK_ALLOC_BYTES_MAX` (32 KiB) with `elem_size >= 1`
    // bounds `count_const` far below `u32::MAX`; the cast can only
    // truncate if that guard is ever loosened.
    debug_assert!(
        count_const <= u32::MAX as u64,
        "stack array count exceeds u32"
    );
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
    let _ = is_zero_fill; // both branches collapse to the same memset call today
    cg.ir().memset(alloca, alignment, fill, len_const)?;
    Ok(Some(alloca))
}

/// Try the `calloc` fast path: when both `count_v` and
/// `sizeof(elem_ty)` are constants, allocate via
/// `calloc(count, size)` instead of `malloc(N) + memset(0)`.
/// Returns `None` if either is dynamic (caller falls back to the
/// generic malloc path).
///
/// `tier` is the sema-stamped allocator choice ([`HugeChoice::Huge`]
/// for a stamped `HugeCalloc`, [`HugeChoice::Libc`] for `LibcCalloc`);
/// codegen transcribes it instead of re-deriving huge-vs-libc from the
/// recomputed size (CONV-001).
pub(super) fn try_calloc_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count_v: IntValue<'ctx>,
    tier: HugeChoice,
) -> Result<Option<PointerValue<'ctx>>, CodegenError> {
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
    // page-aligned, THP-promoted region on Linux. The tier is the
    // sema-stamped one — a `HugeCalloc` buffer is freed by
    // `__axle_runtime_huge_free` (munmap), a `LibcCalloc` buffer by
    // `libc::free`, so codegen must allocate on the stamped tier or the
    // pair mismatches (CONV-001).
    let callee_fn = match tier {
        HugeChoice::Huge => {
            let fn_ty = cg
                .opaque_ptr_type()
                .fn_type(&[i64_ty.into(), i64_ty.into()], false);
            cg.declare_runtime_fn(axle_common::abi::symbol::HUGE_CALLOC, fn_ty)?
        }
        HugeChoice::Libc => cg.declare_runtime_fn(axle_common::abi::symbol::CALLOC, calloc_ty)?,
    };
    let site = cg.ir().call(
        callee_fn,
        &[nmemb.into(), size.into()],
        labels::LL_MALLOC_ARR,
    )?;
    attach_alloc_align(cg, site, elem_ty);
    // The payload byte count is known statically here; tell LLVM the
    // returned pointer is `dereferenceable_or_null(total_bytes)` (the
    // libc OOM contract) so loads can be hoisted / vectorised —
    // parity with the malloc path.
    attach_dereferenceable(cg, site, total_bytes);
    let ptr = expect_ptr(
        llvm_helpers::call_site_basic(site)
            .ok_or_else(|| internal_err(msg::CALLOC_RETURNED_NO_VALUE))?,
        "calloc returns a pointer",
    )?;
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
    site: CallSiteValue<'ctx>,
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
/// or is null (the libc OOM contract).
fn attach_dereferenceable<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    site: CallSiteValue<'ctx>,
    bytes: u64,
) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id("dereferenceable_or_null");
    let attr = cg.context.create_enum_attribute(kind, bytes);
    site.add_attribute(inkwell::attributes::AttributeLoc::Return, attr);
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
/// `bool[2500]`, …), compute the byte count on the Rust side and
/// call `malloc(i32 N)` directly. Falls back to inkwell's helper for
/// dynamic counts.
///
/// `tier` is the sema-stamped allocator choice ([`HugeChoice::Huge`]
/// for a stamped `HugeAlloc`, [`HugeChoice::Libc`] for `LibcMalloc`);
/// codegen transcribes it rather than re-deriving huge-vs-libc from the
/// recomputed `count * sizeof` product, so the buffer is always freed
/// by the allocator sema paired at scope exit (CONV-001).
pub(super) fn malloc_array_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count_v: IntValue<'ctx>,
    tier: HugeChoice,
) -> Result<PointerValue<'ctx>, CodegenError> {
    if let (Some(count_const), Some(elem_size_const)) = (
        count_v.get_zero_extended_constant(),
        static_size_bytes(elem_ty),
    ) {
        // `u64::checked_mul` guards against `count * sizeof` exceeding
        // `u64::MAX`. Sema rejects negative / non-literal counts; on
        // overflow fall through to the dynamic emission path and let
        // LLVM materialise the size expression.
        if let Some(total) = elem_size_const.checked_mul(count_const) {
            // Route through `__axle_runtime_huge_alloc(size: i64)` when
            // sema stamped the huge tier: the runtime calls
            // `mmap(MAP_ANONYMOUS) + madvise(MADV_HUGEPAGE)`, returning a
            // 2 MiB-aligned region the kernel promotes to huge pages, and
            // the buffer is freed by the matching `__axle_runtime_huge_free`
            // (munmap). The signature uses i64 for size since the runtime
            // takes `usize` — matches every target Axle currently emits.
            if tier == HugeChoice::Huge {
                let i64_ty = cg.context.i64_type();
                let size_const = i64_ty.const_int(total, false);
                let huge_ty = cg.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
                let huge = cg.declare_runtime_fn(axle_common::abi::symbol::HUGE_ALLOC, huge_ty)?;
                let site = cg
                    .ir()
                    .call(huge, &[size_const.into()], labels::LL_MALLOC_ARR)?;
                attach_alloc_align(cg, site, elem_ty);
                attach_dereferenceable(cg, site, total);
                let ptr = expect_ptr(
                    llvm_helpers::call_site_basic(site)
                        .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?,
                    "huge_alloc returns a pointer",
                )?;
                return Ok(ptr);
            }
            if total <= u32::MAX as u64 {
                // Small-allocation fast path. The runtime `malloc`
                // takes an `i64` size (see `abi::runtime_fn::MALLOC`);
                // an `i32` argument would leave the register's high
                // bits undefined at the call boundary.
                let i64_ty = cg.context.i64_type();
                let size_const = i64_ty.const_int(total, false);
                let malloc_ty = cg.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
                let malloc = cg.declare_runtime_fn(axle_common::abi::symbol::MALLOC, malloc_ty)?;
                let site = cg
                    .ir()
                    .call(malloc, &[size_const.into()], labels::LL_MALLOC_ARR)?;
                attach_alloc_align(cg, site, elem_ty);
                attach_dereferenceable(cg, site, total);
                let ptr = expect_ptr(
                    llvm_helpers::call_site_basic(site)
                        .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?,
                    "malloc returns a pointer",
                )?;
                return Ok(ptr);
            }
        }
    }
    // Dynamic-count fallback. Compute `count * sizeof(elem)` as an
    // `i64` byte count and route through `emit_libc_malloc` so the
    // call shares the module-wide `malloc(i64)` signature.
    //
    // This path is libc-only by construction: sema stamps `HugeAlloc`
    // only when the count is a positive constant and the static product
    // clears the huge threshold (same `checked_mul` guard as here), so
    // the const-folded branch above always handles a stamped huge tier
    // and the dynamic fallback is reached solely with `tier == Libc`.
    //
    // The element size is taken as a plain `i64` literal via
    // `static_size_bytes` rather than `BasicType::size_of()`. The
    // latter is a symbolic `ptrtoint getelementptr` *constant
    // expression*; folded against a constant count it yields a
    // const-expr `mul`, which LLVM 18 rejects when the module is
    // emitted as bitcode (the stdlib build path). A real runtime
    // `count` keeps the `mul` a genuine instruction either way.
    let i64_ty = cg.context.i64_type();
    // Sign-extend (matching `malloc_array`'s widening) so the count's
    // i64 value is its true signed value; the shared checked-size helper
    // then traps on an overflowing `count * sizeof(elem)` product rather
    // than under-allocating a header-less buffer.
    let count_i64 = if count_v.get_type().get_bit_width() == 64 {
        count_v
    } else {
        cg.mcg
            .builder
            .build_int_s_extend(count_v, i64_ty, labels::LL_MALLOC_ARR)?
    };
    let size_v = match static_size_bytes(elem_ty) {
        Some(sz) => i64_ty.const_int(sz, false),
        // Non-primitive element (struct / array / vector): no static
        // byte size. Reaching here means the count was a runtime value
        // (the static path handles const-count primitive arrays), so
        // the `mul` below is a genuine instruction even with the
        // symbolic `size_of()` operand — no const-expr in the bitcode.
        None => elem_ty
            .size_of()
            .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_UNSIZED_ELEMENT))?,
    };
    let total_bytes =
        crate::hir_codegen::mem::emit_checked_total_bytes(cg, count_i64, size_v, None)?;
    cg.emit_libc_malloc(total_bytes, elem_ty)
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Emit a call to the libc `malloc(i64)` declaration with an `i64`
    /// byte count, attaching `elem_ty`'s alignment to the result. The
    /// one choke point for the dynamic-size heap path: inkwell's
    /// `build_array_malloc` / `build_malloc` auto-declare `malloc` with
    /// their own (32-bit) size type, which then collides with the
    /// `malloc(i64)` the static paths emit — two disagreeing signatures
    /// for one symbol, rejected by `module.verify()`. Routing every
    /// site here keeps the module's `malloc` signature single-valued.
    pub(in crate::hir_codegen) fn emit_libc_malloc(
        &mut self,
        size_bytes: IntValue<'ctx>,
        elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let i64_ty = self.context.i64_type();
        let malloc_ty = self.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
        let malloc = self.declare_runtime_fn(axle_common::abi::symbol::MALLOC, malloc_ty)?;
        let b = &self.mcg.builder;
        let site = b.build_call(malloc, &[size_bytes.into()], labels::LL_MALLOC_ARR)?;
        attach_alloc_align(self, site, elem_ty);
        Ok(expect_ptr(
            llvm_helpers::call_site_basic(site)
                .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?,
            "malloc returns a pointer",
        )?)
    }

    /// Allocate heap storage for one `st`-typed value: `sizeof(st)`
    /// bytes through [`Self::emit_libc_malloc`]. The `new T()` and
    /// spawn-thunk constructor paths share this so neither re-derives
    /// the struct size nor diverges on the `malloc` signature.
    pub(in crate::hir_codegen) fn emit_struct_malloc(
        &mut self,
        st: StructType<'ctx>,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let size = st
            .size_of()
            .ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))?;
        let size_i64 = self.ir().int_z_extend_or_bit_cast(
            size,
            self.context.i64_type(),
            labels::LL_ALLOC_SIZE,
        )?;
        self.emit_libc_malloc(size_i64, st.as_basic_type_enum())
    }
}

/// Static `sizeof(elem_ty)` in bytes for primitive element types.
/// Structs / arrays / vectors aren't covered (their layout depends
/// on the data layout's alignment rules) — the dynamic fallback
/// path handles them.
///
/// Target is `x86_64-pc-windows-msvc` (64-bit), so pointer → 8 bytes.
/// Adding new targets later means refining this table.
pub(in crate::hir_codegen) fn static_size_bytes(
    elem_ty: inkwell::types::BasicTypeEnum<'_>,
) -> Option<u64> {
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

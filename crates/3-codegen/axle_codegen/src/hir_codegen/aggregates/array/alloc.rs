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
//! The tier is the sema-stamped [`HirAllocStrategy`] threaded in by the
//! caller and resolved to its allocator symbol through the single
//! [`resolve_tier`] table, never re-derived here from a recomputed size
//! — the scope-exit free is selected on the same stamped tier, so a
//! divergent local decision would risk a deallocator mismatch (CONV-001).

use inkwell::types::{BasicType, StructType};
use inkwell::values::{CallSiteValue, IntValue, PointerValue};

use super::layout::{align_for_size, elem_size_bytes, AGGREGATE_ALLOC_ALIGN};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::tier_resolver::resolve_tier;
use crate::hir_codegen::mem::emit_checked_total_bytes;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

use crate::hir_codegen::ctx::llvm_helpers;
use axle_codegen_kernel::expect_ptr;
use axle_common::limits::STACK_ALLOC_BYTES_MAX;
use axle_hir::{HirAllocStrategy, HirType};

/// LLVM attribute-kind names handed to inkwell's
/// `Attribute::get_named_enum_kind_id`. Named here so each string appears
/// once rather than inline at its `create_enum_attribute` call site.
const ATTR_ALIGN: &str = "align";
const ATTR_DEREFERENCEABLE_OR_NULL: &str = "dereferenceable_or_null";

/// Stack-allocation fast path: when `count` and `sizeof(elem)` are
/// statically known and their product is ≤ `STACK_ALLOC_BYTES_MAX`,
/// allocate the buffer via an entry-block `alloca [N x T]` and fill
/// it with one `@llvm.memset` of the byte-replicable `fill`.
/// Returns `None` for dynamic counts, oversize requests, or non-
/// byte-replicable fills (caller takes the heap path).
///
/// The size is [`elem_size_bytes`] — the same width sema's
/// `decide_array_repeat` measured the request against when it stamped
/// `StackAlloca`, so the alloca is exactly the buffer that decision was
/// taken for.
pub(super) fn try_stack_alloc_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count_v: IntValue<'ctx>,
    fill: IntValue<'ctx>,
) -> Result<Option<PointerValue<'ctx>>, CodegenError> {
    let count_const = match count_v.get_zero_extended_constant() {
        Some(c) => c,
        None => return Ok(None),
    };
    let elem_size = match elem_size_bytes(cg, elem) {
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
    let align = align_for_size(Some(elem_size));
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    let arr_ty = elem_ty.array_type(count_const as u32);
    let alloca = cg.build_entry_alloca(arr_ty.into(), labels::LL_ARRAY_ALLOCA)?;

    // memset the buffer in one shot. A zero fill folds the `0` immediate
    // into the intrinsic; a non-zero byte-replicable value (e.g.
    // `i32[4](-1)` widened to byte 0xFF) takes the same path.
    let i64_ty = cg.context.i64_type();
    let len_const = i64_ty.const_int(total, false);
    cg.ir().memset(alloca, align, fill, len_const)?;
    Ok(Some(alloca))
}

/// Try the `calloc` fast path: when `count_v` is constant and `elem`
/// carries a storage size, allocate via
/// `calloc(count, size)` instead of `malloc(N) + memset(0)`.
/// Returns `None` if either is dynamic (caller falls back to the
/// generic malloc path).
///
/// `strategy` is the sema-stamped allocator tier (`HugeCalloc` ⇒
/// `__axle_runtime_huge_calloc`, `LibcCalloc` ⇒ `calloc`); its symbol
/// comes from the single [`resolve_tier`] table so codegen transcribes
/// it instead of re-deriving huge-vs-libc from the recomputed size
/// (CONV-001). A `HugeCalloc` buffer is freed by
/// `__axle_runtime_huge_free` (munmap), a `LibcCalloc` buffer by
/// `libc::free`, so the alloc must match the stamped tier.
pub(super) fn try_calloc_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count_v: IntValue<'ctx>,
    strategy: HirAllocStrategy,
) -> Result<Option<PointerValue<'ctx>>, CodegenError> {
    let count_const = match count_v.get_zero_extended_constant() {
        Some(c) => c,
        None => return Ok(None),
    };
    let elem_size = match elem_size_bytes(cg, elem) {
        Some(s) => s,
        None => return Ok(None),
    };
    let align = align_for_size(Some(elem_size));
    let ops = resolve_tier(strategy)?;
    // `calloc` on x86_64-pc-windows-msvc takes two `size_t` (i64)
    // arguments; `__axle_runtime_huge_calloc` shares that signature.
    let i64_ty = cg.context.i64_type();
    let nmemb = i64_ty.const_int(count_const, false);
    let size = i64_ty.const_int(elem_size, false);
    let calloc_ty = cg
        .opaque_ptr_type()
        .fn_type(&[i64_ty.into(), i64_ty.into()], false);
    let total_bytes = count_const.saturating_mul(elem_size);
    let callee_fn = cg.declare_runtime_fn(ops.allocator, calloc_ty)?;
    let site = cg.ir().call(
        callee_fn,
        &[nmemb.into(), size.into()],
        labels::LL_MALLOC_ARR,
    )?;
    attach_alloc_align(cg, site, align);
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
/// element alignment — matching what clang attaches when lowering
/// `malloc(sizeof(T) * N)`. `align` is the element alignment from
/// `layout::elem_align_bytes`, never more than the 8 bytes an Axle scalar
/// reaches, so it stays well inside the `alignof(max_align_t)` (16
/// bytes) libc allocators guarantee on x86-64.
pub(in crate::hir_codegen) fn attach_alloc_align<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    site: CallSiteValue<'ctx>,
    align: u32,
) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(ATTR_ALIGN);
    let attr = cg.context.create_enum_attribute(kind, u64::from(align));
    site.add_attribute(inkwell::attributes::AttributeLoc::Return, attr);
}

/// Attach `dereferenceable_or_null(N)` on a malloc/calloc return so
/// LLVM knows the resulting pointer either points at `N` valid bytes
/// or is null (the libc OOM contract).
pub(in crate::hir_codegen) fn attach_dereferenceable<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    site: CallSiteValue<'ctx>,
    bytes: u64,
) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(ATTR_DEREFERENCEABLE_OR_NULL);
    let attr = cg.context.create_enum_attribute(kind, bytes);
    site.add_attribute(inkwell::attributes::AttributeLoc::Return, attr);
}

/// Allocate a heap buffer big enough for `count * sizeof(elem)`.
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
/// in the binary. When `count_v` is constant and `elem` carries a
/// storage size (the common case — `i32[1024]`,
/// `bool[2500]`, …), compute the byte count on the Rust side and
/// call `malloc(i32 N)` directly. Falls back to inkwell's helper for
/// dynamic counts.
///
/// `strategy` is the sema-stamped allocator tier (`HugeAlloc` ⇒
/// `__axle_runtime_huge_alloc`, `LibcMalloc` ⇒ `malloc`); its symbol
/// comes from the single [`resolve_tier`] table rather than re-deriving
/// huge-vs-libc from the recomputed `count * sizeof` product, so the
/// buffer is always freed by the allocator sema paired at scope exit
/// (CONV-001).
pub(super) fn malloc_array_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count_v: IntValue<'ctx>,
    strategy: HirAllocStrategy,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let ops = resolve_tier(strategy)?;
    let static_elem_size = elem_size_bytes(cg, elem);
    let align = align_for_size(static_elem_size);
    if let (Some(count_const), Some(elem_size_const)) =
        (count_v.get_zero_extended_constant(), static_elem_size)
    {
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
            if ops.is_huge() {
                let i64_ty = cg.context.i64_type();
                let size_const = i64_ty.const_int(total, false);
                let huge_ty = cg.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
                let huge = cg.declare_runtime_fn(ops.allocator, huge_ty)?;
                let site = cg
                    .ir()
                    .call(huge, &[size_const.into()], labels::LL_MALLOC_ARR)?;
                attach_alloc_align(cg, site, align);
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
                let malloc = cg.declare_runtime_fn(ops.allocator, malloc_ty)?;
                let site = cg
                    .ir()
                    .call(malloc, &[size_const.into()], labels::LL_MALLOC_ARR)?;
                attach_alloc_align(cg, site, align);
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
    // Sema stamps `HugeAlloc` only for a positive-constant count whose
    // static product clears the huge threshold (same `checked_mul` guard
    // as above), so the const-folded branch always handles the huge tier
    // and only a libc tier reaches here. A huge tier at the dynamic site
    // would otherwise silently allocate with libc `malloc` yet free with
    // `munmap` — heap corruption — so it is refused, not collapsed.
    if ops.is_huge() {
        return Err(internal_err(msg::MALLOC_ARRAY_BUFFER_HUGE_DYNAMIC));
    }
    // The element size is taken as a plain `i64` literal from the HIR
    // element type's storage size rather than `BasicType::size_of()`.
    // The latter is a symbolic `ptrtoint getelementptr` *constant
    // expression*; folded against a constant count it yields a
    // const-expr `mul`, which LLVM rejects when the module is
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
        cg.ir()
            .int_s_extend(count_v, i64_ty, labels::LL_MALLOC_ARR)?
    };
    let size_v = match static_elem_size {
        Some(sz) => i64_ty.const_int(sz, false),
        // Composite / user element type: no static byte size in the HIR view,
        // so the width comes from the LLVM storage type — as a literal, read
        // off the layout oracle. The `mul` below is a genuine instruction
        // either way (the count is a runtime value here), but a
        // constant-*expression* factor makes the product unreadable to
        // `get_zero_extended_constant`, so the overflow check and the
        // `dereferenceable_or_null` both decline for a composite element and
        // attach for a scalar one — a difference in the element type, not in
        // what is known about the allocation.
        None => {
            let storage = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
            cg.type_alloc_size_i64(storage)
                .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_UNSIZED_ELEMENT))?
        }
    };
    let total_bytes = emit_checked_total_bytes(cg, count_i64, size_v, None)?;
    cg.emit_libc_malloc(total_bytes, align)
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Emit a call to the libc `malloc(i64)` declaration with an `i64`
    /// byte count, attaching `align` (the element alignment from
    /// `layout::elem_align_bytes`) to the result — plus
    /// `dereferenceable_or_null(N)` when the byte count is a compile-time
    /// constant. The one choke point for the dynamic-size heap path:
    /// inkwell's
    /// `build_array_malloc` / `build_malloc` auto-declare `malloc` with
    /// their own (32-bit) size type, which then collides with the
    /// `malloc(i64)` the static paths emit — two disagreeing signatures
    /// for one symbol, rejected by `module.verify()`. Routing every
    /// site here keeps the module's `malloc` signature single-valued.
    pub(in crate::hir_codegen) fn emit_libc_malloc(
        &mut self,
        size_bytes: IntValue<'ctx>,
        align: u32,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let i64_ty = self.context.i64_type();
        let malloc_ty = self.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
        let malloc = self.declare_runtime_fn(axle_common::abi::symbol::MALLOC, malloc_ty)?;
        let site = self
            .ir()
            .call(malloc, &[size_bytes.into()], labels::LL_MALLOC_ARR)?;
        attach_alloc_align(self, site, align);
        // A compile-time-constant request size (e.g. the const-count
        // `malloc<T>(N)` buffer routed through here) lets LLVM know the
        // returned pointer is `dereferenceable_or_null(N)` — the libc OOM
        // contract — so loads through it can be hoisted / vectorised. A
        // dynamic size (the checked-`umul` product) folds to no constant
        // and is left unannotated.
        if let Some(bytes) = size_bytes.get_zero_extended_constant() {
            attach_dereferenceable(self, site, bytes);
        }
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
    ///
    /// The size is a literal ([`ProgramCodegen::struct_alloc_size_i64`]),
    /// which is what lets `emit_libc_malloc` read a count off it and attach
    /// `dereferenceable_or_null(N)` — the same attribute the array path
    /// already earns from its folded byte total.
    pub(in crate::hir_codegen) fn emit_struct_malloc(
        &mut self,
        st: StructType<'ctx>,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let size_i64 = self.struct_alloc_size_i64(st)?;
        // A whole struct, not an array element: no element width applies,
        // so the allocation claims only the alignment every allocator
        // guarantees and lets LLVM widen from the provenance.
        self.emit_libc_malloc(size_i64, AGGREGATE_ALLOC_ALIGN)
    }
}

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

use axle_codegen_kernel::array_type_of;
use inkwell::types::StructType;
use inkwell::values::{IntValue, PointerValue};

use super::layout::{align_for_size, elem_size_bytes, AGGREGATE_ALLOC_ALIGN};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::tier_resolver::resolve_tier;
use crate::hir_codegen::mem::emit_checked_total_bytes;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

use axle_common::limits::STACK_ALLOC_BYTES_MAX;
use axle_hir::{HirAllocStrategy, HirType};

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
    let align = align_for_size(Some(elem_size));
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    // The 32 KiB stack bound puts `count_const` far below `u32::MAX`, so this
    // refusal is unreachable while that bound holds. It is the door and not a
    // `debug_assert` because a release build asserts nothing, and the failure
    // it would let through is an `[N x T]` shorter than the program asked for
    // — every address computed through it landing inside the shorter one.
    let arr_ty = array_type_of(elem_ty, count_const)?;
    let alloca = cg.build_entry_alloca(arr_ty.into(), labels::LL_ARRAY_ALLOCA)?;

    // memset the buffer in one shot. A zero fill folds the `0` immediate
    // into the intrinsic; a non-zero byte-replicable value (e.g.
    // `i32[4](-1)` widened to byte 0xFF) takes the same path.
    let i64_ty = cg.context.i64_type();
    let len_const = cg.ir().const_exact(i64_ty, i128::from(total))?;
    cg.memset_buffer(alloca, align, fill, len_const)?;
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
    let nmemb = cg.ir().const_exact(i64_ty, i128::from(count_const))?;
    let size = cg.ir().const_exact(i64_ty, i128::from(elem_size))?;
    let calloc_ty = cg
        .opaque_ptr_type()
        .fn_type(&[i64_ty.into(), i64_ty.into()], false);
    let total_bytes = count_const.saturating_mul(elem_size);
    let callee_fn = cg.declare_runtime_fn(ops.allocator, calloc_ty)?;
    // The payload byte count is known statically here, so the pointer carries
    // `dereferenceable_or_null(total_bytes)` and loads through it can be
    // hoisted — parity with the malloc path.
    let ptr = cg.emit_checked_alloc(
        callee_fn,
        &[nmemb.into(), size.into()],
        align,
        Some(total_bytes),
    )?;
    Ok(Some(ptr))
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
                let size_const = cg.ir().const_exact(i64_ty, i128::from(total))?;
                let huge_ty = cg.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
                let huge = cg.declare_runtime_fn(ops.allocator, huge_ty)?;
                return cg.emit_checked_alloc(huge, &[size_const.into()], align, Some(total));
            }
            if total <= u32::MAX as u64 {
                // Small-allocation fast path. The runtime `malloc`
                // takes an `i64` size (see `abi::runtime_fn::MALLOC`);
                // an `i32` argument would leave the register's high
                // bits undefined at the call boundary.
                let i64_ty = cg.context.i64_type();
                let size_const = cg.ir().const_exact(i64_ty, i128::from(total))?;
                let malloc_ty = cg.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
                let malloc = cg.declare_runtime_fn(ops.allocator, malloc_ty)?;
                return cg.emit_checked_alloc(malloc, &[size_const.into()], align, Some(total));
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
        Some(sz) => cg.ir().const_exact(i64_ty, i128::from(sz))?,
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
        // Through the checked allocator: it yields a pointer already branched
        // on, with `align` and — for a constant request — the
        // `dereferenceable_or_null(N)` byte count LLVM needs to hoist and
        // vectorise loads through it.
        self.emit_checked_alloc(
            malloc,
            &[size_bytes.into()],
            align,
            size_bytes.get_zero_extended_constant(),
        )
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

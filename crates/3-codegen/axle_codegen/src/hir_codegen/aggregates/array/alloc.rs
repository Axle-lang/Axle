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
use axle_common::limits::STACK_ALLOC_BYTES_MAX;
use axle_hir::{HirAllocStrategy, HirType};
use inkwell::types::StructType;
use inkwell::values::{IntValue, PointerValue};

use super::layout::{align_for_size, elem_size_bytes, AGGREGATE_ALLOC_ALIGN};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::tier_resolver::{resolve_tier, TierOps};
use crate::hir_codegen::mem::emit_checked_total_bytes;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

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
    let alloca = cg.entry_slot(arr_ty.into(), labels::LL_ARRAY_ALLOCA)?;

    // memset the buffer in one shot. A zero fill folds the `0` immediate
    // into the intrinsic; a non-zero byte-replicable value (e.g.
    // `i32[4](-1)` widened to byte 0xFF) takes the same path.
    let i64_ty = cg.context.i64_type();
    let len_const = cg.ir().const_exact(i64_ty, i128::from(total))?;
    cg.memset_buffer(alloca.ptr(), align, fill, len_const)?;
    Ok(Some(alloca.ptr()))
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

    if let Some(ptr) = try_const_total_alloc(cg, &ops, count_v, static_elem_size, align)? {
        return Ok(ptr);
    }

    // Dynamic count: sema stamps `HugeAlloc` only for a positive-constant
    // count whose static product clears the huge threshold — the same
    // `checked_mul` guard the folded path applies — so the huge tier is
    // always handled above and only a libc tier reaches here. A huge tier at
    // a dynamic site would allocate through libc `malloc` and free through
    // `munmap`: heap corruption, so it is refused rather than collapsed.
    if ops.is_huge() {
        return Err(internal_err(msg::MALLOC_ARRAY_BUFFER_HUGE_DYNAMIC));
    }

    let i64_ty = cg.context.i64_type();
    // Sign-extended, matching `malloc_array`'s widening, so the count's i64
    // value is its true signed value and the shared checked-size helper traps
    // on an overflowing `count * sizeof(elem)` rather than under-allocating a
    // header-less buffer.
    let count_i64 = if count_v.get_type().get_bit_width() == 64 {
        count_v
    } else {
        cg.ir()
            .int_s_extend(count_v, i64_ty, labels::LL_MALLOC_ARR)?
    };
    let size_v = elem_size_operand(cg, elem, static_elem_size)?;

    let total_bytes = emit_checked_total_bytes(cg, count_i64, size_v, None)?;
    cg.emit_libc_malloc(total_bytes, align)
}

/// The allocation when both the count and the element width are known, or
/// `None` when either is not — or when their product overflows `u64`, where
/// falling through lets LLVM materialise the size expression instead.
fn try_const_total_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ops: &TierOps,
    count_v: IntValue<'ctx>,
    static_elem_size: Option<u64>,
    align: u32,
) -> Result<Option<PointerValue<'ctx>>, CodegenError> {
    let (Some(count), Some(elem_size)) = (count_v.get_zero_extended_constant(), static_elem_size)
    else {
        return Ok(None);
    };
    // Sema rejects a negative or non-literal count, so the only way past this
    // is a product genuinely beyond `u64`.
    let Some(total) = elem_size.checked_mul(count) else {
        return Ok(None);
    };

    // The huge tier reaches `__axle_runtime_huge_alloc`, which
    // `mmap(MAP_ANONYMOUS)`s and `madvise(MADV_HUGEPAGE)`s a 2 MiB-aligned
    // region the kernel promotes to huge pages; it is freed by the matching
    // `__axle_runtime_huge_free` (munmap).
    if ops.is_huge() {
        return emit_const_sized_alloc(cg, ops.allocator, total, align).map(Some);
    }
    // Everything else is the libc small-allocation path.
    if total <= u64::from(u32::MAX) {
        return emit_const_sized_alloc(cg, ops.allocator, total, align).map(Some);
    }
    Ok(None)
}

/// Call `allocator(i64 total)` and hand back the checked pointer.
///
/// Both tiers take a single `i64` byte count — the runtime's `usize` on every
/// target Axle emits — so an `i32` argument would leave the register's high
/// bits undefined at the call boundary.
fn emit_const_sized_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    allocator: &str,
    total: u64,
    align: u32,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let size = cg.ir().const_exact(i64_ty, i128::from(total))?;
    let fn_ty = cg.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
    let allocator = cg.declare_runtime_fn(allocator, fn_ty)?;
    cg.emit_checked_alloc(allocator, &[size.into()], align, Some(total))
}

/// One element's width as an `i64` *literal*.
///
/// A literal and not `BasicType::size_of()`: the latter is a symbolic
/// `ptrtoint getelementptr` constant expression, and folded against a
/// constant count it yields a const-expr `mul` LLVM rejects when the module
/// is emitted as bitcode — the stdlib build path.
///
/// A composite or user element carries no static size in the HIR view, so its
/// width is read off the layout oracle instead. The product below is a real
/// instruction either way, the count being a runtime value here; what a
/// constant-*expression* factor would cost is readability to
/// `get_zero_extended_constant`, which is why the overflow check and the
/// `dereferenceable_or_null` attach for a scalar element and decline for a
/// composite one — a difference in the element type, not in what is known
/// about the allocation.
fn elem_size_operand<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    static_elem_size: Option<u64>,
) -> Result<IntValue<'ctx>, CodegenError> {
    match static_elem_size {
        Some(sz) => Ok(cg.ir().const_exact(cg.context.i64_type(), i128::from(sz))?),
        None => {
            let storage = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
            cg.type_alloc_size_i64(storage)
                .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_UNSIZED_ELEMENT))
        }
    }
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

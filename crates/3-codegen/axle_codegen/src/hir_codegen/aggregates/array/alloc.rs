//! Heap-/stack-buffer allocation for `T[N](v)`.
//!
//! Three entry points with progressive fall-through:
//!
//! * `try_stack_alloc_buffer`: entry-block `alloca [N x T]` when the total size
//!   is within `STACK_ALLOC_BYTES_MAX` and the fill byte is byte-replicable.
//! * `try_calloc_buffer`: `calloc(count, size)` (or
//!   `__axle_runtime_huge_calloc` for the huge tier) for a constant `count` and
//!   `sizeof(elem)`.
//! * `malloc_array_buffer`: the generic `malloc` / huge-alloc fallback, with a
//!   folded size when possible.
//!
//! The tier is the sema-stamped [`HirAllocStrategy`], resolved to its allocator
//! symbol through [`resolve_tier`] and never re-derived from a recomputed size:
//! the scope-exit free is selected on the same stamp, so a divergent local
//! decision would pair mismatched deallocators.

use axle_common::abi::symbol;
use axle_common::limits::{ALLOCATION_ALIGN, STACK_ALLOC_BYTES_MAX};
use axle_common::IntBits;
use axle_hir::{HirAllocStrategy, HirType};

use axle_codegen_kernel::annotate::ProvenAlignment;
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::ir::{Int, Pointer};
use axle_codegen_kernel::types;
use axle_codegen_kernel::types::StructRepr;

use super::layout::{elem_alignment, elem_size_bytes};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::tier_resolver::{resolve_tier, TierOps};
use crate::hir_codegen::mem::emit_checked_total_bytes;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// An entry-block `alloca [N x T]` filled by one `@llvm.memset` of the
/// byte-replicable `fill`, when `count` and `sizeof(elem)` are static and their
/// product is within `STACK_ALLOC_BYTES_MAX`. `None` (the caller takes the heap
/// path) for a dynamic count or an oversize request.
///
/// The size is [`elem_size_bytes`], the width sema's `decide_array_repeat`
/// measured when it stamped `StackAlloca`, so the alloca is the buffer that
/// decision was taken for.
pub(super) fn try_stack_alloc_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count_v: Int<'ctx>,
    fill: Int<'ctx>,
) -> Result<Option<Pointer<'ctx>>, CodegenError> {
    let count_const = match count_v.zero_extended() {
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
    let align = elem_alignment(cg, elem)?;
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    // The stack bound keeps `count_const` far below `u32::MAX`; the typed refusal
    // rather than a `debug_assert` because a short `[N x T]` misplaces addresses.
    let arr_ty = types::array_type_of(elem_ty, count_const)?;
    let alloca = cg.entry_slot(arr_ty.into(), labels::LL_ARRAY_ALLOCA)?;

    // A non-zero byte-replicable fill (`i32[4](-1)` as byte 0xFF) takes the same
    // path as zero.
    let i64_ty = cg.types().int(IntBits::B64);
    let len_const = cg.ir().const_exact(i64_ty, i128::from(total))?;
    cg.memset_buffer(alloca.ptr(), align.bytes(), fill, len_const)?;
    Ok(Some(alloca.ptr()))
}

/// `calloc(count, size)` instead of `malloc(N) + memset(0)`, when `count_v` is
/// constant and `elem` has a storage size; `None` otherwise (the caller falls
/// back to the generic malloc path).
///
/// `strategy` is the sema-stamped tier (`HugeCalloc` is
/// `__axle_runtime_huge_calloc`, `LibcCalloc` is `calloc`). A `HugeCalloc`
/// buffer is freed by `__axle_runtime_huge_free` and a `LibcCalloc` one by
/// `libc::free`, so the allocation must match the stamp.
pub(super) fn try_calloc_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count_v: Int<'ctx>,
    strategy: HirAllocStrategy,
) -> Result<Option<Pointer<'ctx>>, CodegenError> {
    let count_const = match count_v.zero_extended() {
        Some(c) => c,
        None => return Ok(None),
    };
    let elem_size = match elem_size_bytes(cg, elem) {
        Some(s) => s,
        None => return Ok(None),
    };
    let align = elem_alignment(cg, elem)?;
    let ops = resolve_tier(strategy)?;
    let i64_ty = cg.types().int(IntBits::B64);
    let nmemb = cg.ir().const_exact(i64_ty, i128::from(count_const))?;
    let size = cg.ir().const_exact(i64_ty, i128::from(elem_size))?;
    let total_bytes = count_const.saturating_mul(elem_size);
    let callee_fn = cg.declare_runtime(ops.allocator)?;
    // The static byte count lets loads through the pointer be hoisted, as on the
    // malloc path.
    let ptr = cg.emit_checked_alloc(
        callee_fn,
        &CallArgs::new().and(nmemb).and(size),
        align,
        Some(total_bytes),
    )?;
    Ok(Some(ptr))
}

/// A heap buffer of `count * sizeof(elem)` bytes.
///
/// A constant `count_v` over an `elem` with a storage size folds the byte count
/// into a literal, because a `getelementptr null` size-of constant expression
/// survives into the binary at `-O0`. A dynamic count takes the checked
/// `count * sizeof(elem)` product.
///
/// `strategy` is the sema-stamped tier (`HugeAlloc` is
/// `__axle_runtime_huge_alloc`, `LibcMalloc` is `malloc`), so the buffer is freed
/// by the allocator sema paired at scope exit.
pub(super) fn malloc_array_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count_v: Int<'ctx>,
    strategy: HirAllocStrategy,
) -> Result<Pointer<'ctx>, CodegenError> {
    let ops = resolve_tier(strategy)?;
    let static_elem_size = elem_size_bytes(cg, elem);
    let align = elem_alignment(cg, elem)?;

    if let Some(ptr) = try_const_total_alloc(cg, &ops, count_v, static_elem_size, align)? {
        return Ok(ptr);
    }

    // Sema stamps `HugeAlloc` only for a positive-constant count, handled above;
    // at a dynamic site it would malloc through libc and free through `munmap`.
    if ops.is_huge() {
        return Err(internal_err(msg::MALLOC_ARRAY_BUFFER_HUGE_DYNAMIC));
    }

    let i64_ty = cg.types().int(IntBits::B64);
    // Sign-extended, as in `malloc_array`, so the checked-size helper traps on an
    // overflowing product instead of under-allocating.
    let count_i64 = if count_v.bits() == IntBits::B64.bits() {
        count_v
    } else {
        cg.ir()
            .int_s_extend(count_v, i64_ty, labels::LL_MALLOC_ARR)?
    };
    let size_v = elem_size_operand(cg, elem, static_elem_size)?;

    let total_bytes = emit_checked_total_bytes(cg, count_i64, size_v, None)?;
    cg.emit_libc_malloc(total_bytes, align)
}

/// The allocation when both the count and the element width are known; `None`
/// when either is not, or their product overflows `u64` (the caller then takes
/// the checked product).
fn try_const_total_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ops: &TierOps,
    count_v: Int<'ctx>,
    static_elem_size: Option<u64>,
    align: ProvenAlignment,
) -> Result<Option<Pointer<'ctx>>, CodegenError> {
    let (Some(count), Some(elem_size)) = (count_v.zero_extended(), static_elem_size) else {
        return Ok(None);
    };
    // Sema rejects a negative or non-literal count, so only a product beyond
    // `u64` lands here.
    let Some(total) = elem_size.checked_mul(count) else {
        return Ok(None);
    };

    // The huge tier always takes the folded total; the libc tier only up to
    // `u32::MAX`.
    if ops.is_huge() || total <= u64::from(u32::MAX) {
        return emit_const_sized_alloc(cg, ops.allocator, total, align).map(Some);
    }
    Ok(None)
}

/// Calls `allocator(i64 total)` and returns the checked pointer. Both tiers take
/// the runtime's `usize`, so an `i32` argument would leave the register's high
/// bits undefined.
fn emit_const_sized_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    allocator: &str,
    total: u64,
    align: ProvenAlignment,
) -> Result<Pointer<'ctx>, CodegenError> {
    let size = cg
        .ir()
        .const_exact(cg.types().int(IntBits::B64), i128::from(total))?;
    let allocator = cg.declare_runtime(allocator)?;
    cg.emit_checked_alloc(allocator, &CallArgs::new().and(size), align, Some(total))
}

/// One element's width as an `i64` *literal*, not `BasicType::size_of()`: that
/// is a symbolic `ptrtoint getelementptr` constant expression, which folded
/// against a constant count yields a const-expr `mul` LLVM rejects when the
/// module is emitted as bitcode (the stdlib build path).
///
/// A composite or user element has no static size in the HIR view, so its width
/// is read off the layout oracle. The overflow check and
/// `dereferenceable_or_null` attach only for a scalar element, whose width
/// `Int::zero_extended` reads as a literal.
fn elem_size_operand<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    static_elem_size: Option<u64>,
) -> Result<Int<'ctx>, CodegenError> {
    match static_elem_size {
        Some(sz) => Ok(cg
            .ir()
            .const_exact(cg.types().int(IntBits::B64), i128::from(sz))?),
        None => {
            let storage = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
            cg.type_alloc_size_i64(storage)
                .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_UNSIZED_ELEMENT))
        }
    }
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// A checked `malloc(size_bytes)` carrying `align` (the proof from
    /// `layout::elem_alignment`) and, for a constant size,
    /// `dereferenceable_or_null(N)`. The one choke point of the heap path: a
    /// pointer with neither attribute is one LLVM will not hoist a load through.
    pub(in crate::hir_codegen) fn emit_libc_malloc(
        &mut self,
        size_bytes: Int<'ctx>,
        align: ProvenAlignment,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        let malloc = self.declare_runtime(symbol::MALLOC)?;
        self.emit_checked_alloc(
            malloc,
            &CallArgs::new().and(size_bytes),
            align,
            size_bytes.zero_extended(),
        )
    }

    /// Heap storage for one `st`-typed value, shared by the `new T()` and
    /// spawn-thunk paths. The size is a literal
    /// ([`ProgramCodegen::struct_alloc_size_i64`]), which lets
    /// [`Self::emit_libc_malloc`] attach `dereferenceable_or_null(N)`.
    pub(in crate::hir_codegen) fn emit_struct_malloc(
        &mut self,
        st: StructRepr<'ctx>,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        let size_i64 = self.struct_alloc_size_i64(st)?;
        // No element width applies, so claim what every allocator guarantees.
        self.emit_libc_malloc(size_i64, ProvenAlignment::claim(ALLOCATION_ALIGN)?)
    }
}

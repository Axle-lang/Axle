//! The growth half of `new T[count]`: a site sema stamped as superseding an
//! earlier buffer reuses that block through `realloc` instead of allocating,
//! and clears the part of a zeroed request the old contents do not cover.
//!
//! Entry: the strategy is one of the malloc-family tiers; sema never grows a
//! frame slot or an arena block, and the caller refuses those before reaching
//! here.

use axle_common::abi::symbol;
use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_common::IntBits;
use axle_hir::HirType;

use axle_codegen_llvm_kernel::annotate::ProvenAlignment;
use axle_codegen_llvm_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::{IntCmp, Signedness};
use axle_codegen_llvm_kernel::ir::{ElemGep, Int, Pointer};

use crate::error::CodegenError;
use crate::hir_codegen::mem::array_size::{array_total_bytes, ArraySize, CountBound};
use crate::hir_codegen::mem::dynamic_array_alloc_base;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Clears the part of a grown buffer that lies past the `preserved` elements the
/// replaced copy carried over, so a `realloc` of a zeroed buffer ends in the
/// same state as an allocation plus a copy would have: old contents first,
/// zeros after.
///
/// `realloc` keeps only what the old block held and leaves the rest to the
/// allocator, and the old block may have held more than the copy preserved, so
/// the clear starts at `preserved`, not at the old length.
pub(super) fn zero_grown_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    elements: Pointer<'ctx>,
    preserved: Int<'ctx>,
    total: Int<'ctx>,
) -> Result<(), CodegenError> {
    // A copy count of zero or less copied nothing and the guard lets it through
    // (`realloc_guard`), so it keeps nothing here: left negative, the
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
pub(super) fn emit_buffer_realloc<'ctx, 'hir>(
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

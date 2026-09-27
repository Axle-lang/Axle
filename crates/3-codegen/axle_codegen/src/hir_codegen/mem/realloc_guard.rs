//! The guard a checked copy leaves in front of the `realloc` that replaced it.
//!
//! A copy loop whose accesses were guarded aborted at the first index past
//! either buffer; `realloc` aborts on nothing. When sema stamps the copy
//! [`CopyBounds::Checked`](axle_hir::CopyBounds::Checked), the count the loop
//! ran to is compared here, before the `realloc`, to what both buffers hold —
//! the old one's length and the new count. Past either, it aborts as the loop
//! did: at index `min(old, new)`, on a buffer of that length. Within both,
//! `realloc` keeps exactly what the loop copied.
//!
//! Every value is an `i64` and every comparison signed, as the loop's `i < n`
//! was: a count of zero or less copied nothing and aborts nothing.
//!
//! The old buffer may be null (a field never allocated), and its length is
//! then 0. It is read through an address that is always loadable — the
//! header's length slot, or a zeroed slot when the buffer is null — never
//! from the word before null.

use axle_common::IntBits;
use axle_hir::{HirExpr, ScalarSignedness};

use axle_codegen_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Addr, Int, Pointer};

use crate::error::CodegenError;
use crate::hir_codegen::mem::IndexGuard;
use crate::hir_codegen::mem::{self, ObjectHeaders};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Abort when the copy's count, `preserved`, passes the old buffer at
/// `old_user` or the `new_count` elements of its replacement.
pub(in crate::hir_codegen) fn emit_realloc_copy_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    old_user: Pointer<'ctx>,
    preserved: &HirExpr,
    new_count: Int<'ctx>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let written = cg.lower_int(preserved)?;
    let count = cg.match_int_width(written, i64_ty, ScalarSignedness::Signed)?;
    let old_len = old_length(cg, old_user)?;
    let shorter = cg.ir().int_min(
        Signedness::Signed,
        old_len,
        new_count,
        labels::LL_BULK_SHORTER,
    )?;
    let past = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Gt),
        count,
        shorter,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    mem::emit_bounds_trap(
        cg,
        IndexGuard::Condition {
            bad: past,
            index: shorter,
            len: shorter,
        },
    )?;
    Ok(())
}

/// The old buffer's length, 0 when it is null.
fn old_length<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    old_user: Pointer<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let zero_slot = cg
        .ir()
        .alloca_in_entry(i64_ty, labels::LL_REALLOC_ZERO_LEN)?;
    cg.ir()
        .store_at(Addr::assume(zero_slot, i64_ty), i64_ty.const_zero())?;
    let len_slot = cg
        .ir()
        .array_len_field(old_user, labels::LL_ARR_HDR_LEN_GEP)?;
    let null = cg.pointer_type().const_null();
    let is_null =
        cg.ir()
            .ptr_compare(IntCmp::Eq, old_user, null, labels::LL_REALLOC_OLD_IS_NULL)?;
    let slot = cg.ir().select(
        is_null,
        zero_slot,
        len_slot.ptr(),
        labels::LL_REALLOC_OLD_LEN_ADDR,
    )?;
    let len = cg
        .ir()
        .load_at(Addr::assume(slot, i64_ty), labels::LL_REALLOC_OLD_LEN)?;
    Ok(downcast::expect_int(len, "an array length is an integer")?)
}

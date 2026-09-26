//! The check a bulk copy owes when sema could not prove its range inside both
//! buffers (`BulkBounds::Checked`).
//!
//! The loop the copy replaced guarded every index and stopped the program at
//! the first one past either buffer. This stops it on the same input, before
//! the copy: a range that copies nothing checks nothing, and one that copies
//! anything traps when `lo < 0` or when `count` passes either buffer's length
//! from `lo`. The report names the index the loop would have stopped at — `lo`
//! itself when it is negative or already past the shorter buffer, else that
//! shorter length — against the shorter length.
//!
//! A side whose length source is `Unknown` had no guard in the loop — nothing
//! to compare against — and contributes no check here either; with both
//! unknown nothing is emitted.
//!
//! Every value is an `i64` and every comparison is signed; `len − lo` cannot
//! wrap once `lo ≥ 0` is part of the same test, so `lo + count` is never
//! formed.

use axle_hir::{HirExpr, HirLenSource};

use axle_codegen_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_kernel::ir::Int;

use crate::error::CodegenError;
use crate::hir_codegen::{mem, runtime_call, ProgramCodegen};
use crate::labels;

/// One buffer of a checked copy: the place it is read from, and where its
/// element count lives.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct BulkSide<'h> {
    pub(in crate::hir_codegen) receiver: &'h HirExpr,
    pub(in crate::hir_codegen) len: HirLenSource,
}

/// Trap unless `count` elements from `lo` lie inside both `dst` and `src`,
/// or `count` is zero.
pub(in crate::hir_codegen) fn trap_outside<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    lo: Int<'ctx>,
    count: Int<'ctx>,
    dst: BulkSide<'_>,
    src: BulkSide<'_>,
) -> Result<(), CodegenError> {
    let (dst_len, src_len) = match (known_len(cg, dst)?, known_len(cg, src)?) {
        (Some(d), Some(s)) => (d, s),
        (Some(one), None) | (None, Some(one)) => (one, one),
        (None, None) => return Ok(()),
    };
    let zero = cg.ir().const_like(lo, 0)?;
    let cmp = |rel| IntCmp::signed(rel);

    let copies = cg
        .ir()
        .int_compare(cmp(OrderRel::Gt), count, zero, labels::LL_IDX_BOUNDS_CMP)?;
    let below = cg
        .ir()
        .int_compare(cmp(OrderRel::Lt), lo, zero, labels::LL_IDX_BOUNDS_CMP)?;
    let dst_room = cg.ir().int_sub(dst_len, lo, labels::LL_SUB)?;
    let src_room = cg.ir().int_sub(src_len, lo, labels::LL_SUB)?;
    let past_dst = cg.ir().int_compare(
        cmp(OrderRel::Gt),
        count,
        dst_room,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    let past_src = cg.ir().int_compare(
        cmp(OrderRel::Gt),
        count,
        src_room,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    let past = cg.ir().cond_or(past_dst, past_src, labels::LL_OR)?;
    let outside = cg.ir().cond_or(below, past, labels::LL_OR)?;
    let bad = cg.ir().cond_and(copies, outside, labels::LL_AND)?;

    let dst_shorter = cg.ir().int_compare(
        cmp(OrderRel::Lt),
        dst_len,
        src_len,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    let shorter = cg
        .ir()
        .select(dst_shorter, dst_len, src_len, labels::LL_BULK_SHORTER)?;
    let lo_past_shorter =
        cg.ir()
            .int_compare(cmp(OrderRel::Gt), lo, shorter, labels::LL_IDX_BOUNDS_CMP)?;
    let first_faulting = cg.ir().cond_or(below, lo_past_shorter, labels::LL_OR)?;
    let reported = cg
        .ir()
        .select(first_faulting, lo, shorter, labels::LL_BULK_REPORTED)?;
    runtime_call::emit_oob_guard(
        cg,
        bad,
        reported,
        shorter,
        labels::LL_IDX_BOUNDS_PANIC,
        labels::LL_IDX_BOUNDS_OK,
        labels::LL_IDX_BOUNDS_CALL,
    )
}

/// The length of `side`'s buffer, or `None` when it has none to read.
fn known_len<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    side: BulkSide<'_>,
) -> Result<Option<Int<'ctx>>, CodegenError> {
    match side.len {
        HirLenSource::Unknown => Ok(None),
        HirLenSource::Const(_) | HirLenSource::Header => {
            Ok(Some(mem::stamped_array_len(cg, side.receiver, side.len)?))
        }
    }
}

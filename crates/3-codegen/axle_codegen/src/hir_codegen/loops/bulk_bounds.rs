//! The check a bulk copy owes when sema could not prove its range inside both
//! buffers (`BulkBounds::Checked`).
//!
//! The loop the copy replaced guarded every index and stopped the program at
//! the first one past either buffer. This stops it on the same input, before
//! the copy: a range that copies nothing checks nothing, and one that copies
//! anything traps when `lo < 0` or when `count` passes either buffer's length
//! from `lo`.
//!
//! The report names the index the loop would have stopped at — `lo`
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

use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_llvm_kernel::ir::Int;

use crate::error::CodegenError;
use crate::hir_codegen::mem::IndexGuard;
use crate::hir_codegen::{mem, ProgramCodegen};
use crate::labels;

/// The `i64` start and clamped element count of a bulk operation.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct BulkRange<'ctx> {
    /// First element touched.
    pub(in crate::hir_codegen) lo: Int<'ctx>,
    /// Number of elements, never negative.
    pub(in crate::hir_codegen) count: Int<'ctx>,
}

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
    range: BulkRange<'ctx>,
    dst: BulkSide<'_>,
    src: BulkSide<'_>,
) -> Result<(), CodegenError> {
    let BulkRange { lo, count } = range;
    let (dst_len, src_len) = match (dst.known_len(cg)?, src.known_len(cg)?) {
        (Some(d), Some(s)) => (d, s),
        // Giving the unknown side the known length makes its test the known
        // side's: one expression, and no trap from a length it never had.
        (Some(one), None) | (None, Some(one)) => (one, one),
        (None, None) => return Ok(()),
    };
    let zero = cg.ir().const_exact(lo.repr(), 0)?;

    let copies = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Gt),
        count,
        zero,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    let below = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Lt),
        lo,
        zero,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    let dst_room = cg.ir().int_sub(dst_len, lo, labels::LL_SUB)?;
    let src_room = cg.ir().int_sub(src_len, lo, labels::LL_SUB)?;
    let past_dst = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Gt),
        count,
        dst_room,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    let past_src = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Gt),
        count,
        src_room,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    let past = cg.ir().cond_or(past_dst, past_src, labels::LL_OR)?;
    let outside = cg.ir().cond_or(below, past, labels::LL_OR)?;
    let bad = cg.ir().cond_and(copies, outside, labels::LL_AND)?;

    let shorter = cg.ir().int_min(
        Signedness::Signed,
        dst_len,
        src_len,
        labels::LL_BULK_SHORTER,
    )?;
    let lo_past_shorter = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Gt),
        lo,
        shorter,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    let first_faulting = cg.ir().cond_or(below, lo_past_shorter, labels::LL_OR)?;
    let reported = cg
        .ir()
        .select(first_faulting, lo, shorter, labels::LL_BULK_REPORTED)?;
    mem::emit_bounds_trap(
        cg,
        IndexGuard::Condition {
            bad,
            index: reported,
            len: shorter,
        },
    )?;
    Ok(())
}

impl BulkSide<'_> {
    /// The length of this side's buffer, or `None` when it has none to read.
    fn known_len<'ctx>(
        self,
        cg: &mut ProgramCodegen<'ctx, '_>,
    ) -> Result<Option<Int<'ctx>>, CodegenError> {
        match self.len {
            HirLenSource::Unknown => Ok(None),
            HirLenSource::Const(_) | HirLenSource::Header => {
                Ok(Some(mem::stamped_array_len(cg, self.receiver, self.len)?))
            }
        }
    }
}

#[cfg(test)]
#[path = "bulk_bounds_tests.rs"]
mod tests;

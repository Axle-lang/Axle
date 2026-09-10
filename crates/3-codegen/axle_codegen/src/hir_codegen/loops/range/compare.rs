//! Range-loop header pieces: destructure the `for-of` pattern + iterable
//! into the induction local and its `HirRangeBinary`, and emit the bounds
//! compare that decides whether the loop body runs this iteration. Called
//! by [`super::for_of_range`]; emits IR only through the guarded builder.

use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Block;
use axle_hir::HirExpr;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::{numeric, ProgramCodegen};
use crate::labels;

/// Step 1 — destructure for-of pattern + RangeBinary iterable.
/// Sema must only route a RangeBinary to this lowering, so a
/// non-Range iterable is a sema bug surfaced as Internal.
pub(super) fn unpack_range_pattern<'a>(
    pattern: &axle_hir::HirForPattern,
    iterable: &'a HirExpr,
) -> Result<(axle_hir::LocalId, &'a axle_hir::HirRangeBinary), CodegenError> {
    use axle_hir::{HirExprKind, HirForPattern};

    let local_id = match pattern {
        HirForPattern::Identifier(id) => *id,
        HirForPattern::Destructure(_) => {
            return Err(internal_err(msg::FOR_OF_RANGE_DESTRUCTURE_UNSUPPORTED));
        }
    };
    let range = match &iterable.kind {
        HirExprKind::RangeBinary(r) => r,
        _ => {
            return Err(internal_err(msg::FOR_OF_RANGE_NOT_RANGEBINARY));
        }
    };
    Ok((local_id, range))
}

/// Header step — emit `i < hi` (or `i <= hi`) in the current
/// block and branch to `body_bb` / `exit_bb`. The phi for `i` was
/// already created by the caller; we just consume its SSA value.
/// The shape of a range-loop bounds test: the induction value, the
/// element type, the upper bound, the two target blocks, and the two
/// flags (inclusivity + signedness) that pick the LLVM predicate.
/// Grouped so the seven shape parameters travel as one named unit.
pub(super) struct RangeCompare<'ctx, 'a> {
    pub(super) i_value: BasicValueEnum<'ctx>,
    pub(super) elem_ty: &'a axle_hir::HirType,
    pub(super) hi_expr: &'a HirExpr,
    pub(super) inclusive: bool,
    pub(super) body_bb: Block<'ctx>,
    pub(super) exit_bb: Block<'ctx>,
    pub(super) both_bounds_nonneg: bool,
    /// The sema-stamped bound on this loop's iteration count — the
    /// back-edge `!prof` weight reads it rather than deriving a count
    /// from `hi_expr`.
    pub(super) trip_count: axle_hir::HirTripCount,
}

pub(super) fn emit_range_compare<'ctx, 'hir, 'a>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cmp: RangeCompare<'ctx, 'a>,
) -> Result<(), CodegenError> {
    let hi_val = cg.lower_expr(cmp.hi_expr)?;
    let hi_val = numeric::coerce_numeric(cg, hi_val, cmp.elem_ty)?;
    // Two facts, and a 2x2 table of predicates is what it took to spell them as
    // one LLVM token: the bound's inclusivity is the relation, and whether both
    // ends are proven non-negative is the reading.
    let rel = if cmp.inclusive {
        OrderRel::Le
    } else {
        OrderRel::Lt
    };
    let of = Signedness::from_signed(!cmp.both_bounds_nonneg);
    let cond = cg.ir().int_compare(
        IntCmp::ordered(rel, of),
        downcast::expect_int(cmp.i_value, "range induction value is an integer")?,
        downcast::expect_int(hi_val, "range upper bound is an integer")?,
        labels::LL_LOOP_IND_CMP,
    )?;
    let br = cg.ir().cond_br(cond, cmp.body_bb, cmp.exit_bb)?;
    branch_weights::attach(cg.md(), br, BranchProfile::LoopContinuation(cmp.trip_count))?;
    Ok(())
}

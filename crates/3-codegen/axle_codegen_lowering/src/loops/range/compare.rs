//! Range-loop header pieces: destructure the `for-of` pattern + iterable
//! into the induction local and its `HirRangeBinary`, and emit the bounds
//! compare that decides whether the loop body runs this iteration. Called
//! by [`super::for_of_range`]; emits IR only through the guarded builder.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirTripCount, RangeSignedness};

use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};
use axle_hir::stmt::HirForPattern;

use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Block, Value};

use crate::error::{internal_err, msg, CodegenError};
use crate::expr::range_value::UpperBound;
use crate::labels;
use crate::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::{numeric, ProgramCodegen};

/// Destructures the for-of pattern and its `RangeBinary` iterable into the
/// induction local and the range. Sema routes only a `RangeBinary` here, so
/// anything else is an internal error.
pub(super) fn unpack_range_pattern<'a>(
    pattern: &HirForPattern,
    iterable: &'a HirExpr,
) -> Result<(LocalId, &'a HirRangeBinary), CodegenError> {
    let local_id = match pattern {
        HirForPattern::Identifier(id) => *id,
        HirForPattern::Destructure(_) => {
            return Err(internal_err(msg::FOR_OF_RANGE_DESTRUCTURE_UNSUPPORTED));
        }
    };
    let HirExprKind::RangeBinary(range) = &iterable.kind else {
        return Err(internal_err(msg::FOR_OF_RANGE_NOT_RANGEBINARY));
    };
    Ok((local_id, range))
}

/// A range-loop bounds test: the induction value, the element type, the upper
/// bound, the two target blocks, and the inclusivity and signedness that pick
/// the LLVM predicate.
pub(super) struct RangeCompare<'ctx, 'a> {
    pub(super) i_value: Value<'ctx>,
    pub(super) elem_ty: &'a HirType,
    pub(super) hi_expr: &'a HirExpr,
    pub(super) upper: UpperBound,
    pub(super) body_bb: Block<'ctx>,
    pub(super) exit_bb: Block<'ctx>,
    /// How the induction and the bound are compared: unsigned only when sema
    /// proved both bounds non-negative.
    pub(super) signedness: Signedness,
    /// The sema-stamped bound on the iteration count, read by the back-edge
    /// `!prof` weight instead of deriving a count from `hi_expr`.
    pub(super) trip_count: HirTripCount,
}

impl RangeCompare<'_, '_> {
    /// The header compare's reading of a range's `RangeSignedness` stamp:
    /// unsigned only when both bounds are proven non-negative.
    pub(super) fn reading_of(stamp: RangeSignedness) -> Signedness {
        match stamp {
            RangeSignedness::BothNonNeg => Signedness::Unsigned,
            RangeSignedness::MixedSigned => Signedness::Signed,
        }
    }
}

/// Emits `i < hi` (or `i <= hi`) in the current block and branches to `body_bb`
/// / `exit_bb`, consuming the SSA value of the caller's φ for `i`.
pub(super) fn emit_range_compare<'ctx, 'hir, 'a>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cmp: RangeCompare<'ctx, 'a>,
) -> Result<(), CodegenError> {
    let hi_val = cg.lower_expr(cmp.hi_expr)?;
    let hi_val = numeric::coerce_numeric(cg, hi_val, &cmp.hi_expr.ty, cmp.elem_ty)?;
    // The bound's inclusivity is the relation; the signedness is the reading.
    let rel = match cmp.upper {
        UpperBound::Inclusive => OrderRel::Le,
        UpperBound::Exclusive => OrderRel::Lt,
    };
    let cond = cg.ir().int_compare(
        IntCmp::ordered(rel, cmp.signedness),
        downcast::expect_int(cmp.i_value, "range induction value is an integer")?,
        downcast::expect_int(hi_val, "range upper bound is an integer")?,
        labels::LL_LOOP_IND_CMP,
    )?;
    let br = cg.ir().cond_br(cond, cmp.body_bb, cmp.exit_bb)?;
    branch_weights::attach(cg.md(), br, BranchProfile::LoopContinuation(cmp.trip_count))?;
    Ok(())
}

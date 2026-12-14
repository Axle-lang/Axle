//! What the entry door keeps of the HIR loop for the exit door.
//!
//! The engine's description carries the loop's meaning and none of its nodes.
//! The pieces the rebuilt loop must be made of again — the scalar value a
//! broadcast stands for, the place a buffer is, the accumulator's local, the
//! bounds and the original body for the remainder — travel here, indexed by the
//! engine's own ids so the plan's answers find them without a second walk.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::RangeSignedness;
use axle_interval::RangeInclusion;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirBlock;

use axle_sema_kernel::vectorize::{ExprId, Loop};

use super::bounds::{BufferSite, LaneSpan};

/// The local one reduction folds into.
pub(super) struct AccumulatorSite {
    pub(super) local: LocalId,
    pub(super) ty: HirType,
}

/// The HIR a described loop is rebuilt from.
pub(super) struct LoopSite {
    pub(super) induction: LocalId,
    /// The range's element type: the vector loop's counter has it too.
    pub(super) counter_ty: HirType,
    pub(super) lo: HirExpr,
    pub(super) hi: HirExpr,
    pub(super) inclusion: RangeInclusion,
    pub(super) range_signedness: RangeSignedness,
    /// The original body, cloned verbatim for the scalar remainder.
    pub(super) body: HirBlock,
    pub(super) span: Span,
    /// The scalar each broadcast node stands for.
    pub(super) invariants: HashMap<ExprId, HirExpr>,
    /// Indexed by `BufferId`.
    pub(super) buffers: Vec<BufferSite>,
    /// Indexed by `AccumulatorId`.
    pub(super) accumulators: Vec<AccumulatorSite>,
    /// The counter of a `while` read as this range: the local the exit door
    /// leaves at the end of the range, as the scalar loop would have.
    pub(super) counter_after: Option<LocalId>,
    /// The index of every access of `body` whose guard the vector loop
    /// restates before its first test.
    pub(super) prechecked: HashSet<HirNodeId>,
}

impl LoopSite {
    /// The span the vector main loop covers.
    pub(super) fn lane_span(&self) -> LaneSpan<'_> {
        LaneSpan {
            lo: &self.lo,
            hi: &self.hi,
            inclusion: self.inclusion,
        }
    }
}

/// What crosses from the entry door to the exit door.
pub(super) struct Entered {
    pub(super) description: Loop,
    pub(super) site: LoopSite,
}

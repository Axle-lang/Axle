//! Whether an inclusive range loop's last step stays inside the counter type —
//! stamped on [`crate::stmt::HirLoopMeta`], read by codegen's range latch.
//!
//! `lo..=hi` steps from `hi` to `hi + 1` once, and that step leaves the
//! counter type exactly when `hi` is the type's last value. A literal `hi`
//! below that value settles the question for every iteration, so the proof is
//! made once in sema (`axle_sema_passes::hir_analyses::trip_count`) and codegen reads
//! the verdict (CONV-001).

use axle_hir_core::ty::HirType;

use crate::expr::HirRangeBinary;

/// What sema proved about the step an inclusive range loop takes after its
/// last body iteration.
///
/// One-sided by construction: [`MayLeaveCounterType`](Self::MayLeaveCounterType)
/// keeps the guarded latch, which is correct for every bound, so a prover that
/// gives up forfeits a faster loop and never miscompiles one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum InclusiveStep {
    /// Nothing proven: `hi` may be the counter type's last value at run time.
    #[default]
    MayLeaveCounterType,
    /// `hi` is a literal strictly below the counter type's last value, so
    /// `i + 1` is representable for every `i <= hi`.
    StaysInCounterType,
}

impl InclusiveStep {
    /// The verdict for `range` iterated as a counter of type `counter`.
    ///
    /// An exclusive range, a non-literal `hi`, a `hi` outside the counter's
    /// window and a counter that is not a machine integer all answer
    /// [`Self::MayLeaveCounterType`].
    pub fn for_range(range: &HirRangeBinary, counter: &HirType) -> Self {
        if !range.inclusive {
            return Self::MayLeaveCounterType;
        }
        let (Some(kind), Some(hi)) = (counter.int_kind(), range.hi.as_int_literal()) else {
            return Self::MayLeaveCounterType;
        };
        match kind.contains(hi) && hi < kind.max() {
            true => Self::StaysInCounterType,
            false => Self::MayLeaveCounterType,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::verdict::RangeSignedness;

    use super::*;
    use crate::expr::{HirExpr, HirExprKind};

    fn literal(value: i128, ty: HirType) -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(value),
        ))
    }

    fn range(hi: Box<HirExpr>, inclusive: bool, ty: HirType) -> HirRangeBinary {
        HirRangeBinary {
            inclusive,
            lo: literal(0, ty),
            hi,
            signedness: RangeSignedness::default(),
        }
    }

    #[test]
    fn test_inclusive_step_literal_below_type_max_stays_in_type() {
        let r = range(literal(100, HirType::I32), true, HirType::I32);
        assert_eq!(
            InclusiveStep::for_range(&r, &HirType::I32),
            InclusiveStep::StaysInCounterType
        );
        let r = range(
            literal(i128::from(i32::MAX) - 1, HirType::I32),
            true,
            HirType::I32,
        );
        assert_eq!(
            InclusiveStep::for_range(&r, &HirType::I32),
            InclusiveStep::StaysInCounterType
        );
    }

    #[test]
    fn test_inclusive_step_literal_equal_to_type_max_may_leave_type() {
        let r = range(
            literal(i128::from(i32::MAX), HirType::I32),
            true,
            HirType::I32,
        );
        assert_eq!(
            InclusiveStep::for_range(&r, &HirType::I32),
            InclusiveStep::MayLeaveCounterType
        );
        let r = range(literal(i128::from(u8::MAX), HirType::U8), true, HirType::U8);
        assert_eq!(
            InclusiveStep::for_range(&r, &HirType::U8),
            InclusiveStep::MayLeaveCounterType
        );
    }

    #[test]
    fn test_inclusive_step_runtime_bound_may_leave_type() {
        let hi = Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        ));
        let r = range(hi, true, HirType::I32);
        assert_eq!(
            InclusiveStep::for_range(&r, &HirType::I32),
            InclusiveStep::MayLeaveCounterType
        );
    }

    #[test]
    fn test_inclusive_step_exclusive_range_may_leave_type() {
        let r = range(literal(100, HirType::I32), false, HirType::I32);
        assert_eq!(
            InclusiveStep::for_range(&r, &HirType::I32),
            InclusiveStep::MayLeaveCounterType
        );
    }

    #[test]
    fn test_inclusive_step_literal_outside_counter_window_may_leave_type() {
        let r = range(literal(300, HirType::U8), true, HirType::U8);
        assert_eq!(
            InclusiveStep::for_range(&r, &HirType::U8),
            InclusiveStep::MayLeaveCounterType
        );
    }
}

//! Scalar-type range helpers for the interval analysis.
//!
//! Two pure functions the evaluator leans on to keep its transfer functions
//! sound against two's-complement wrap: [`int_type_range`] gives the value
//! window of an integer scalar type, and [`fit_or_top`] collapses a computed
//! interval to ⊤ unless it wholly fits that window (a bound that overflows the
//! type is not a sound value bound). No evaluation state — split out of `eval`
//! so the evaluator stays the routing match and these stay the type algebra.

use axle_hir::HirType;
use axle_sema_kernel::interval::Interval;

/// Keep `v` only when it wholly fits the result type's range `ty_range`; a
/// bound exceeding the type could wrap, so the value is unknown ⇒ ⊤. This is
/// the discipline `+ − × <<` and the narrowing cast share: the interval is an
/// exact bound only when no wrap is possible. `ty_range == None` (non-integer /
/// unknown width) is likewise ⊤.
pub(crate) fn fit_or_top(v: Interval, ty_range: Option<Interval>) -> Interval {
    match ty_range {
        Some(t) if v.le(t) => v,
        _ => Interval::top(),
    }
}

/// The value range of an integer scalar type — used to decide whether a
/// narrowing cast preserves its operand's range (no bits lost iff the operand
/// already fits the target). `None` for non-integer / unknown-width types,
/// which keeps the caller at ⊤.
pub(crate) fn int_type_range(ty: &HirType) -> Option<Interval> {
    let (lo, hi) = match ty {
        HirType::I8 => (i8::MIN as i128, i8::MAX as i128),
        HirType::I16 => (i16::MIN as i128, i16::MAX as i128),
        HirType::I32 => (i32::MIN as i128, i32::MAX as i128),
        HirType::I64 => (i64::MIN as i128, i64::MAX as i128),
        _ => return None,
    };
    Some(Interval::range(lo, hi))
}

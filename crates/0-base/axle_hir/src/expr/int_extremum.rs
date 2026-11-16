//! [`IntExtremum`] — which of `min` / `max` a signed-integer call computes.
//!
//! `a.min(b)` is lowered to a call of an ordinary stdlib function, so past that
//! point nothing in the call says it picks one of its two arguments. Sema stamps
//! the identity on the call where the primitive method is resolved; the interval
//! interpreter and the relational graph read it to bound the result by its
//! operands instead of treating the call as opaque.

use axle_common::abi::stdlib_math;
use axle_sema_kernel::interval::Interval;

/// Which of the two operands a signed `min` / `max` call returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntExtremum {
    /// `a.min(b)` — the smaller operand.
    Min,
    /// `a.max(b)` — the larger operand.
    Max,
}

impl IntExtremum {
    /// The extremum the stdlib function `method` computes, or `None` for any
    /// other routine. `method` is the name a primitive method resolves to
    /// (`primitive_methods::numeric_method`); only the signed `i32` / `i64`
    /// rows are named.
    pub fn of_method(method: &str) -> Option<Self> {
        match method {
            stdlib_math::I32_MIN_OF | stdlib_math::I64_MIN_OF => Some(Self::Min),
            stdlib_math::I32_MAX_OF | stdlib_math::I64_MAX_OF => Some(Self::Max),
            _ => None,
        }
    }

    /// The interval of the result when the operands lie in `lhs` and `rhs`.
    pub fn over(self, lhs: Interval, rhs: Interval) -> Interval {
        match self {
            Self::Min => lhs.min_with(rhs),
            Self::Max => lhs.max_with(rhs),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_of_method_names_the_signed_rows_only() {
        assert_eq!(
            IntExtremum::of_method(stdlib_math::I32_MIN_OF),
            Some(IntExtremum::Min)
        );
        assert_eq!(
            IntExtremum::of_method(stdlib_math::I64_MAX_OF),
            Some(IntExtremum::Max)
        );
        assert_eq!(IntExtremum::of_method(stdlib_math::U32_MIN_OF), None);
        assert_eq!(IntExtremum::of_method(stdlib_math::F64_MIN), None);
    }

    #[test]
    fn test_over_applies_the_matching_interval_transfer() {
        let wide = Interval::range(-50, 50);
        let cap = Interval::constant(9);
        assert_eq!(IntExtremum::Min.over(wide, cap), Interval::range(-50, 9));
        assert_eq!(IntExtremum::Max.over(wide, cap), Interval::range(9, 50));
    }
}

//! The concrete-window judgment an indexed access lowering asks.
//!
//! [`crate::bounds::discharge`] answers `0 ≤ index < bound` for a *tracked
//! term* from a store, which is what an analysis holds.
//!
//! A lowering has something else: the index's own `[lo, hi)` range, already
//! inferred. [`window_standing`] asks the same question of that window, so the
//! two paths judge an access with one arithmetic — an `i128` comparison that a
//! window top past `u64::MAX` cannot wrap back inside the array.

/// Where a concrete index window `[lo, hi)` stands against a constant length.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowStanding {
    /// Every value is in bounds: `0 ≤ lo` and `hi ≤ len`.
    InBounds,
    /// Every value is below zero: `hi ≤ 0`.
    Negative,
    /// The window's known top reaches the length: `hi > len`. The endpoints and
    /// the length travel with the answer so the caller can report the window.
    PastBound {
        /// The window's lower endpoint.
        lo: i128,
        /// The window's exclusive upper endpoint.
        hi: i128,
        /// The length the window was judged against.
        len: u64,
    },
    /// An endpoint is unknown, the window is empty, or there is no length to
    /// judge against: keep the check.
    Unknown,
}

/// Judge a concrete index window against a constant array length: the same
/// `0 ≤ index < len` question [`crate::bounds::discharge`] asks of a tracked
/// term, asked of a window the caller already holds.
///
/// `lo` / `hi` are the window's half-open `[lo, hi)` endpoints, each `None`
/// when unknown; `len` is the array's constant length, `None` for a dynamic
/// array.
///
/// A window with no length still answers the half that needs none — every value
/// below zero — and is [`Unknown`](WindowStanding::Unknown) otherwise.
///
/// The comparison is `i128`, so a window whose exclusive top overflows a
/// narrower type is judged past the length rather than wrapping back inside it.
///
/// A positive answer carries exactly the weight [`crate::bounds::discharge`]'s
/// `true` does, and [`Unknown`](WindowStanding::Unknown) is its `false` — keep
/// the check, never a proven violation.
///
/// An empty window (`lo ≥ hi`) is dead code and rejects nothing.
#[must_use = "the standing decides whether a window may be trusted or must keep its check"]
pub fn window_standing(lo: Option<i128>, hi: Option<i128>, len: Option<u64>) -> WindowStanding {
    let Some(hi) = hi else {
        return WindowStanding::Unknown;
    };
    if let Some(lo) = lo {
        if lo >= hi {
            return WindowStanding::Unknown;
        }
    }
    if hi <= 0 {
        return WindowStanding::Negative;
    }
    let (Some(lo), Some(len)) = (lo, len) else {
        return WindowStanding::Unknown;
    };
    if hi > i128::from(len) {
        return WindowStanding::PastBound { lo, hi, len };
    }
    if lo >= 0 {
        return WindowStanding::InBounds;
    }
    WindowStanding::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_window_standing_an_unknown_lower_endpoint_keeps_the_check_under_a_length() {
        assert_eq!(
            window_standing(None, Some(3), Some(4)),
            WindowStanding::Unknown
        );
    }

    #[test]
    fn test_window_standing_an_unknown_top_keeps_the_check_whatever_the_lower() {
        assert_eq!(
            window_standing(Some(-5), None, Some(4)),
            WindowStanding::Unknown
        );
        assert_eq!(
            window_standing(Some(1), None, None),
            WindowStanding::Unknown
        );
    }

    #[test]
    fn test_window_standing_a_negative_top_is_negative_without_a_length() {
        assert_eq!(
            window_standing(None, Some(-7), None),
            WindowStanding::Negative
        );
    }

    #[test]
    fn test_window_standing_the_single_cell_at_the_top_is_in_bounds() {
        assert_eq!(
            window_standing(Some(3), Some(4), Some(4)),
            WindowStanding::InBounds
        );
    }

    #[test]
    fn test_window_standing_a_top_past_u64_max_is_past_the_bound_not_wrapped() {
        assert_eq!(
            window_standing(Some(0), Some(i128::MAX), Some(u64::MAX)),
            WindowStanding::PastBound {
                lo: 0,
                hi: i128::MAX,
                len: u64::MAX,
            }
        );
    }

    #[test]
    fn test_window_standing_an_extreme_negative_lower_endpoint_is_not_proven_in_bounds() {
        assert_eq!(
            window_standing(Some(i128::MIN), Some(2), Some(4)),
            WindowStanding::Unknown
        );
    }

    #[test]
    fn test_window_standing_a_zero_length_array_is_past_by_any_positive_top() {
        assert_eq!(
            window_standing(Some(0), Some(1), Some(0)),
            WindowStanding::PastBound {
                lo: 0,
                hi: 1,
                len: 0,
            }
        );
    }

    #[test]
    fn test_window_standing_past_the_bound_needs_a_known_lower_endpoint() {
        assert_eq!(
            window_standing(None, Some(5), Some(4)),
            WindowStanding::Unknown
        );
    }
}

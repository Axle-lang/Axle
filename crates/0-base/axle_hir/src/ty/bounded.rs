//! Bounded integers — `i32<0..28>`: an integer whose slot declares a window
//! narrower than its machine kind.
//!
//! # Where the type lives
//!
//! A bounded type is a fact about a **slot** — a parameter, a local, a field, a
//! return — and never about a value. [`HirExpr::new`](crate::HirExpr::new)
//! peels it, so every expression reads as its base integer and arithmetic,
//! comparison and indexing are untouched by it. What a window promises is
//! established where a value is stored into the slot: sema wraps the stored
//! value in a checked narrowing whose target is the bounded type, and the
//! interval analyses read the declared window as a premise for the slot's
//! reads because every store went through that check.
//!
//! # Why the base is a `HirType`
//!
//! `base` is the primitive integer the slot is laid out as (`I32`, `U8`, …), so
//! every layout, ABI and instruction question is answered by recursing into it
//! and no table has a second spelling of the width. `IntKind` carries no serde
//! derive, and the base is already the serialisable spelling of one.

use axle_common::IntKind;
use axle_sema_kernel::arith_fit::Window;

use super::HirType;

/// The values a bounded integer holds: `[lo, hi]`, both inclusive.
///
/// Normalised at construction by sema (`a..b` half-open becomes `[a, b - 1]`),
/// so nothing downstream asks whether the upper bound belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BoundedWindow {
    /// Smallest value the slot holds.
    pub lo: i128,
    /// Largest value the slot holds.
    pub hi: i128,
}

impl BoundedWindow {
    /// The kernel's window for the same values, `None` when `lo > hi` — a
    /// declaration the lowering refuses, so a consumer that meets one reads it as
    /// a premise it does not have.
    pub fn window(self) -> Option<Window> {
        Window::declared(self.lo, self.hi)
    }

    /// The range as an author writes it between the angle brackets: half-open
    /// (`0..28`) when the exclusive end is itself a value of `base`, inclusive
    /// (`0..=255`) when it would not be — which is the one spelling that still
    /// names a window ending at the base's maximum.
    pub fn written(self, base: Option<IntKind>) -> String {
        let exclusive_end = self
            .hi
            .checked_add(1)
            .filter(|end| base.is_some_and(|kind| kind.contains(*end)));
        match exclusive_end {
            Some(end) => format!("{}..{}", self.lo, end),
            None => format!("{}..={}", self.lo, self.hi),
        }
    }
}

/// What a bounded integer slot promises: its window and the machine integer the
/// slot is laid out as.
///
/// The pair a back end needs to state the promise in the integer's own width and
/// signedness. Only a window that is ordered and lies inside the integer's range
/// is one, so a consumer never meets a declaration the lowering refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotWindow {
    /// The machine integer the slot is laid out as.
    pub kind: IntKind,
    /// The values the slot holds, both ends inclusive.
    pub window: BoundedWindow,
}

impl HirType {
    /// The promise this slot type makes, `None` for every type that is not a
    /// bounded integer with a well-formed window.
    pub fn slot_window(&self) -> Option<SlotWindow> {
        let HirType::Bounded { base, window } = self else {
            return None;
        };
        let kind = base.int_kind()?;
        let ordered = window.lo <= window.hi;
        let inside = kind.contains(window.lo) && kind.contains(window.hi);
        match ordered && inside {
            true => Some(SlotWindow {
                kind,
                window: *window,
            }),
            false => None,
        }
    }

    /// This type with a declared window taken off: `i32<0..28>` is `i32`, every
    /// other type is itself.
    pub fn peel_bounds(&self) -> &HirType {
        if let HirType::Bounded { base, .. } = self {
            base
        } else {
            self
        }
    }

    /// [`Self::peel_bounds`] on an owned type — the form an expression's type
    /// takes.
    pub fn into_peeled_bounds(self) -> HirType {
        if let HirType::Bounded { base, .. } = self {
            return *base;
        }
        self
    }

    /// The window a bounded slot declares, `None` for any other type.
    pub fn declared_window(&self) -> Option<BoundedWindow> {
        if let HirType::Bounded { window, .. } = self {
            Some(*window)
        } else {
            None
        }
    }

    /// The bounded type holding `window` over the integer `base`.
    pub fn bounded(base: HirType, window: BoundedWindow) -> HirType {
        HirType::Bounded {
            base: Box::new(base),
            window,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> BoundedWindow {
        BoundedWindow { lo: 0, hi: 27 }
    }

    #[test]
    fn test_peel_bounds_takes_the_window_off_and_leaves_other_types() {
        let bounded = HirType::bounded(HirType::I32, window());
        assert_eq!(bounded.peel_bounds(), &HirType::I32);
        assert_eq!(HirType::I64.peel_bounds(), &HirType::I64);
        assert_eq!(bounded.into_peeled_bounds(), HirType::I32);
    }

    #[test]
    fn test_declared_window_is_only_a_bounded_slots() {
        let bounded = HirType::bounded(HirType::U8, window());
        assert_eq!(bounded.declared_window(), Some(window()));
        assert_eq!(HirType::U8.declared_window(), None);
    }

    #[test]
    fn test_written_prefers_half_open_and_falls_back_at_the_maximum() {
        assert_eq!(window().written(HirType::I32.int_kind()), "0..28");
        let to_the_top = BoundedWindow { lo: 0, hi: 255 };
        assert_eq!(to_the_top.written(HirType::U8.int_kind()), "0..=255");
        assert_eq!(window().written(None), "0..=27");
    }

    #[test]
    fn test_window_of_a_reversed_declaration_is_refused() {
        assert_eq!(
            window().window(),
            Window::declared(0, 27),
            "an ordered declaration maps to the kernel window"
        );
        assert_eq!(BoundedWindow { lo: 9, hi: 3 }.window(), None);
    }

    #[test]
    fn test_slot_window_names_the_integer_and_the_window() {
        let bounded = HirType::bounded(HirType::U8, window());
        assert_eq!(
            bounded.slot_window(),
            Some(SlotWindow {
                kind: IntKind::U8,
                window: window(),
            })
        );
    }

    #[test]
    fn test_slot_window_is_absent_for_a_slot_that_promises_nothing() {
        assert_eq!(HirType::I32.slot_window(), None);
        assert_eq!(HirType::F64.slot_window(), None);
        let reversed = BoundedWindow { lo: 9, hi: 3 };
        assert_eq!(HirType::bounded(HirType::I32, reversed).slot_window(), None);
    }

    #[test]
    fn test_slot_window_refuses_a_window_past_its_integer() {
        let past_u8 = BoundedWindow { lo: 0, hi: 300 };
        assert_eq!(HirType::bounded(HirType::U8, past_u8).slot_window(), None);
        let below_u8 = BoundedWindow { lo: -1, hi: 3 };
        assert_eq!(HirType::bounded(HirType::U8, below_u8).slot_window(), None);
    }

    #[test]
    fn test_bounded_reads_as_its_base_integer() {
        let bounded = HirType::bounded(HirType::U8, window());
        assert!(bounded.is_integer());
        assert_eq!(bounded.int_kind(), HirType::U8.int_kind());
    }
}

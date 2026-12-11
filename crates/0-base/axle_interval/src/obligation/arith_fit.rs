//! Window obligations — does a value, or the result of an operation, stay inside
//! the window its type gives it?
//!
//! An integer operation is exact only while its mathematical result fits the
//! result type: `250 + 10` is `260`, which a `u8` cannot hold. The language
//! refuses a value outside the window rather than wrapping it into another one,
//! so every `+ − × neg` and every narrowing conversion poses one question: **is
//! the result inside the window?** This module states it once and answers it,
//! for every caller (the operation's check, a conversion's check, and later an
//! assignment to a type that declares a narrower window).
//!
//! Language-agnostic (L0, R-09): a window is two `i128` bounds, built from an
//! [`IntKind`] or from a declared range; operands are the [`Interval`]s the
//! caller's analyses proved.
//!
//! **Sound, not complete.** [`FitVerdict::Unproven`] means *keep the runtime
//! check*. The interval transfers saturate at ±∞ instead of wrapping, so a
//! result that could leave the window is never read as one that stays.
//!
//! **⊥ proves nothing.** An empty operand interval sits at the contradictory end
//! of the lattice and read literally would prove every obligation; it is
//! answered [`FitVerdict::Unproven`], as the kernel's bounds obligation answers
//! it.

use axle_common::IntKind;

use crate::lattice::Interval;

/// The values a slot may hold: `[lo, hi]`, both inclusive.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Window {
    /// Smallest value the window holds.
    pub lo: i128,
    /// Largest value the window holds.
    pub hi: i128,
}

impl Window {
    /// Every value an integer of `kind` can hold.
    pub const fn of_kind(kind: IntKind) -> Self {
        Window {
            lo: kind.min(),
            hi: kind.max(),
        }
    }

    /// The window a type declares narrower than its integer kind, `[lo, hi]`
    /// both inclusive. `None` for an empty declaration (`lo > hi`): a window
    /// holding no value would read every obligation as unprovable and every
    /// premise drawn from it as a contradiction.
    #[must_use]
    pub const fn declared(lo: i128, hi: i128) -> Option<Self> {
        match lo <= hi {
            true => Some(Window { lo, hi }),
            false => None,
        }
    }

    /// The window as the interval of the values it holds.
    pub fn interval(self) -> Interval {
        Interval::range(self.lo, self.hi)
    }

    /// Whether every value of `interval` lies inside the window. ⊥ does not.
    fn holds(self, interval: Interval) -> bool {
        match interval {
            Interval::Empty => false,
            Interval::Range { .. } => interval.le(Interval::Range {
                lo: self.lo,
                hi: self.hi,
            }),
        }
    }
}

/// The integer operations whose result may leave the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArithKind {
    Add,
    Sub,
    Mul,
    /// Unary negation; the right operand of its obligation is ignored.
    Neg,
}

/// Does `lhs <op> rhs` stay inside `window`?
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ArithObligation {
    /// The operation whose result is asked about.
    pub op: ArithKind,
    /// What the analyses proved about the left operand.
    pub lhs: Interval,
    /// What the analyses proved about the right operand; ignored for `Neg`.
    pub rhs: Interval,
    /// The window the result must stay inside.
    pub window: Window,
}

/// Does a value stay inside `window` — a narrowing conversion, or a store into
/// a slot whose type declares a narrower window?
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ValueObligation {
    /// What the analyses proved about the value.
    pub value: Interval,
    /// The window the value must stay inside.
    pub window: Window,
}

/// The answer to an obligation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FitVerdict {
    /// Every reachable value stays inside the window: no check is needed.
    Proven,
    /// Not shown to stay inside: the runtime check stays.
    Unproven,
}

impl FitVerdict {
    fn of(holds: bool) -> Self {
        match holds {
            true => FitVerdict::Proven,
            false => FitVerdict::Unproven,
        }
    }
}

/// Answer an operation's obligation from its operands' intervals.
#[must_use]
pub fn arith_verdict(o: &ArithObligation) -> FitVerdict {
    if o.lhs.is_empty() || (o.op != ArithKind::Neg && o.rhs.is_empty()) {
        return FitVerdict::Unproven;
    }
    let result = match o.op {
        ArithKind::Add => o.lhs.add(o.rhs),
        ArithKind::Sub => o.lhs.sub(o.rhs),
        ArithKind::Mul => o.lhs.mul(o.rhs),
        ArithKind::Neg => o.lhs.neg(),
    };
    FitVerdict::of(o.window.holds(result))
}

/// Answer a value's obligation from its interval.
#[must_use]
pub fn value_verdict(o: &ValueObligation) -> FitVerdict {
    FitVerdict::of(o.window.holds(o.value))
}

#[cfg(test)]
mod tests {
    use super::*;

    const U8: Window = Window::of_kind(IntKind::U8);
    const I8: Window = Window::of_kind(IntKind::I8);

    fn add(lhs: Interval, rhs: Interval, window: Window) -> FitVerdict {
        arith_verdict(&ArithObligation {
            op: ArithKind::Add,
            lhs,
            rhs,
            window,
        })
    }

    #[test]
    fn test_arith_verdict_add_inside_the_window_is_proven() {
        let v = add(Interval::range(0, 100), Interval::range(0, 100), U8);
        assert_eq!(v, FitVerdict::Proven);
    }

    #[test]
    fn test_arith_verdict_add_reaching_past_the_window_is_unproven() {
        let v = add(Interval::range(250, 250), Interval::range(10, 10), U8);
        assert_eq!(v, FitVerdict::Unproven);
    }

    #[test]
    fn test_arith_verdict_unknown_operand_is_unproven() {
        let v = add(Interval::top(), Interval::constant(1), U8);
        assert_eq!(v, FitVerdict::Unproven);
    }

    #[test]
    fn test_arith_verdict_empty_operand_proves_nothing() {
        let v = add(Interval::empty(), Interval::constant(1), U8);
        assert_eq!(v, FitVerdict::Unproven);
    }

    #[test]
    fn test_arith_verdict_neg_of_the_minimum_is_unproven() {
        let v = arith_verdict(&ArithObligation {
            op: ArithKind::Neg,
            lhs: Interval::range(-128, 0),
            rhs: Interval::empty(),
            window: I8,
        });
        assert_eq!(v, FitVerdict::Unproven);
        let v = arith_verdict(&ArithObligation {
            op: ArithKind::Neg,
            lhs: Interval::range(-127, 0),
            rhs: Interval::empty(),
            window: I8,
        });
        assert_eq!(v, FitVerdict::Proven);
    }

    #[test]
    fn test_arith_verdict_sub_below_zero_leaves_an_unsigned_window() {
        let v = arith_verdict(&ArithObligation {
            op: ArithKind::Sub,
            lhs: Interval::range(0, 10),
            rhs: Interval::constant(1),
            window: U8,
        });
        assert_eq!(v, FitVerdict::Unproven);
    }

    #[test]
    fn test_value_verdict_declared_window_is_narrower_than_the_kind() {
        let window = Window::declared(0, 27).expect("0..=27 is a non-empty window");
        let fits = |value| value_verdict(&ValueObligation { value, window });
        assert_eq!(fits(Interval::range(0, 27)), FitVerdict::Proven);
        assert_eq!(fits(Interval::range(0, 28)), FitVerdict::Unproven);
        assert_eq!(fits(Interval::range(-1, 5)), FitVerdict::Unproven);
        assert_eq!(window.interval(), Interval::range(0, 27));
    }

    #[test]
    fn test_window_declared_accepts_an_ordered_pair_including_a_single_value() {
        assert_eq!(Window::declared(0, 27), Some(Window { lo: 0, hi: 27 }));
        assert_eq!(Window::declared(5, 5), Some(Window { lo: 5, hi: 5 }));
    }

    #[test]
    fn test_window_declared_refuses_a_reversed_pair() {
        assert_eq!(Window::declared(28, 0), None);
        assert_eq!(Window::declared(1, 0), None);
    }

    #[test]
    fn test_value_verdict_narrowing_fits_only_inside_the_target() {
        let fits = |value| value_verdict(&ValueObligation { value, window: I8 });
        assert_eq!(fits(Interval::range(0, 127)), FitVerdict::Proven);
        assert_eq!(fits(Interval::range(0, 200)), FitVerdict::Unproven);
        assert_eq!(fits(Interval::empty()), FitVerdict::Unproven);
    }
}

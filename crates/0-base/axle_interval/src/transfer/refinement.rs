//! Narrowing and branch refinement for [`Interval`].
//!
//! `narrow` is the descending-chain dual of widening; the `narrow_*` family is
//! what a comparison edge applies to an operand. Both only ever shrink an
//! interval, so a refined bound is still a superset of the concrete values that
//! take the edge.

use crate::lattice::endpoint::{sat_add, sat_sub};
use crate::lattice::{Interval, NEG_INF, POS_INF};

impl Interval {
    /// Interval narrowing `old △ new` — the descending-chain dual of
    /// [`Interval::widen`] that *recovers* the precision a widening threw away.
    /// An endpoint the widening pushed out to ∓∞ may move back inward to `new`'s
    /// endpoint; a finite endpoint stays put, so the descending sequence
    /// terminates (a step can only turn an infinity finite, never the reverse,
    /// and there are two of them). Sound: the result stays ⊒ `self ⊓ new`, so it
    /// never drops a value the true fixpoint keeps.
    pub fn narrow(self, new: Interval) -> Interval {
        match (self, new) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo: a, hi: b }, Interval::Range { lo: c, hi: d }) => {
                Interval::range(
                    if a == NEG_INF { c } else { a },
                    if b == POS_INF { d } else { b },
                )
            }
        }
    }

    /// Refine `self` on the edge where `self < y` holds for some `y ∈ bound`:
    /// keep only the values below `bound`'s upper endpoint (`x < bound.hi`, i.e.
    /// `x <= bound.hi - 1`). Sound — no `x` with a satisfying witness is dropped
    /// — and never wider than `self` (it meets a half-line into it).
    pub fn narrow_lt(self, bound: Interval) -> Interval {
        match bound {
            Interval::Empty => Interval::Empty,
            Interval::Range { hi, .. } => self.meet(Interval::Range {
                lo: NEG_INF,
                hi: sat_sub(hi, 1),
            }),
        }
    }

    /// Refine `self` on the edge where `self <= y` for some `y ∈ bound`: keep
    /// only `x <= bound.hi`. The `<=` sibling of [`Interval::narrow_lt`].
    pub fn narrow_le(self, bound: Interval) -> Interval {
        match bound {
            Interval::Empty => Interval::Empty,
            Interval::Range { hi, .. } => self.meet(Interval::Range { lo: NEG_INF, hi }),
        }
    }

    /// Refine `self` on the edge where `self > y` for some `y ∈ bound`: keep
    /// only the values above `bound`'s lower endpoint (`x > bound.lo`, i.e.
    /// `x >= bound.lo + 1`).
    pub fn narrow_gt(self, bound: Interval) -> Interval {
        match bound {
            Interval::Empty => Interval::Empty,
            Interval::Range { lo, .. } => self.meet(Interval::Range {
                lo: sat_add(lo, 1),
                hi: POS_INF,
            }),
        }
    }

    /// Refine `self` on the edge where `self >= y` for some `y ∈ bound`: keep
    /// only `x >= bound.lo`. The `>=` sibling of [`Interval::narrow_gt`].
    pub fn narrow_ge(self, bound: Interval) -> Interval {
        match bound {
            Interval::Empty => Interval::Empty,
            Interval::Range { lo, .. } => self.meet(Interval::Range { lo, hi: POS_INF }),
        }
    }

    /// Refine `self` on the edge where `self == y` for some `y ∈ bound` — the
    /// intersection [`Interval::meet`], since `x` must lie in both.
    pub fn narrow_eq(self, bound: Interval) -> Interval {
        self.meet(bound)
    }

    /// Refine `self` on the edge where `self != y` for some `y ∈ bound`. An
    /// interval carries no hole, so this tightens only when `bound` is a
    /// singleton `[c, c]` sitting on one of `self`'s endpoints — then `c` is
    /// peeled off that end. A wider `bound`, or `c` in `self`'s interior, leaves
    /// `self` untouched. Sound: a peeled `c` is the one value that *fails* the
    /// disequality against the sole `y = c`, never a value that satisfies it.
    pub fn narrow_ne(self, bound: Interval) -> Interval {
        match (self, bound) {
            (Interval::Empty, _) | (_, Interval::Empty) => Interval::Empty,
            (Interval::Range { lo, hi }, Interval::Range { lo: c, hi: d }) => {
                if c != d {
                    return Interval::Range { lo, hi };
                }
                match (lo == c, hi == c) {
                    (true, true) => Interval::Empty,
                    (true, false) => Interval::range(sat_add(c, 1), hi),
                    (false, true) => Interval::range(lo, sat_sub(c, 1)),
                    (false, false) => Interval::Range { lo, hi },
                }
            }
        }
    }
}

//! The interval a storage cell holds when it is written from several places.
//!
//! Pure lattice mechanism (L0): a cell starts as some `initial` value, is
//! overwritten by any number of `stores`, and is always read back through the
//! window its type can hold. Every value the cell can ever contain is one of the
//! initial value or a stored one, so the join of those is a sound bound for any
//! read — no matter the order the stores run in, how often, or whether they run
//! at all. The caller supplies the intervals and decides which cells have no
//! other writer; the join and the width discipline live here once.
//!
//! The width discipline is [`Interval::stored_in`]: a value that does not fit
//! the cell wraps into it, and the wrapped value can land anywhere in the
//! window, so the honest bound for such a store is the whole window — tighter
//! than ⊤, and still a superset of every wrapped result.

use super::Interval;

impl Interval {
    /// The join of every interval in `parts`; the empty family is ⊥, the
    /// identity of the join.
    pub fn join_all<I: IntoIterator<Item = Interval>>(parts: I) -> Interval {
        parts.into_iter().fold(Interval::Empty, Interval::join)
    }

    /// What a cell whose type holds exactly `window` contains right after a
    /// value drawn from `self` is stored into it.
    ///
    /// An interval inside the window is stored as is. One that leaves it wraps,
    /// and a wrapped value can be anything the window holds, so the answer is
    /// the window. ⊥ is answered with the window too: a store that computed no
    /// value is an analysis gap more often than unreachable code, and the window
    /// is the sound reading of both.
    pub fn stored_in(self, window: Interval) -> Interval {
        if !self.is_empty() && self.le(window) {
            self
        } else {
            window
        }
    }

    /// The bound on any read of a cell that starts as `initial`, is overwritten
    /// by each of `stores`, and holds values of `window`.
    ///
    /// Each contribution is first confined to the window, so a store that could
    /// wrap widens the result to the whole window rather than escaping it.
    pub fn cell_contents<I: IntoIterator<Item = Interval>>(
        initial: Interval,
        stores: I,
        window: Interval,
    ) -> Interval {
        Interval::stored_contents(stores, window).join(initial.stored_in(window))
    }

    /// The bound on any read of a cell no value occupies until one of `stores`
    /// writes it, holding values of `window`.
    ///
    /// The caller proves that no read sees a cell before it is written, so the
    /// initial contents contribute nothing: this is the join of the confined
    /// stores alone, and ⊥ when there are none. [`Interval::cell_contents`] with
    /// a ⊥ initial value would not say that, because it reads ⊥ as the window.
    pub fn stored_contents<I: IntoIterator<Item = Interval>>(
        stores: I,
        window: Interval,
    ) -> Interval {
        Interval::join_all(stores.into_iter().map(|store| store.stored_in(window)))
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntKind;

    use super::*;
    use crate::interval::{NEG_INF, POS_INF};

    /// Endpoint ladder with both sentinels, so the grid reaches the saturating
    /// edges as well as the small values.
    const LADDER: [i128; 9] = [NEG_INF, -300, -1, 0, 1, 127, 255, 300, POS_INF];

    fn grid() -> Vec<Interval> {
        let mut all = vec![Interval::Empty];
        for &lo in &LADDER {
            for &hi in &LADDER {
                if lo <= hi {
                    all.push(Interval::Range { lo, hi });
                }
            }
        }
        all
    }

    fn contains(iv: Interval, v: i128) -> bool {
        match iv {
            Interval::Empty => false,
            Interval::Range { lo, hi } => lo <= v && v <= hi,
        }
    }

    #[test]
    fn test_join_all_empty_family_is_bottom() {
        assert_eq!(Interval::join_all([]), Interval::Empty);
    }

    #[test]
    fn test_join_all_singleton_family_is_that_interval() {
        for iv in grid() {
            assert_eq!(Interval::join_all([iv]), iv);
        }
    }

    #[test]
    fn test_join_all_ignores_bottom_parts() {
        let a = Interval::range(2, 5);
        assert_eq!(Interval::join_all([Interval::Empty, a, Interval::Empty]), a);
        assert_eq!(
            Interval::join_all([Interval::Empty, Interval::Empty]),
            Interval::Empty
        );
    }

    #[test]
    fn test_join_all_spans_disjoint_parts() {
        assert_eq!(
            Interval::join_all([Interval::constant(0), Interval::range(10, 12)]),
            Interval::range(0, 12)
        );
    }

    #[test]
    fn test_join_all_with_both_infinities_is_top() {
        assert_eq!(
            Interval::join_all([Interval::range(NEG_INF, 0), Interval::range(5, POS_INF)]),
            Interval::top()
        );
    }

    #[test]
    fn test_join_all_is_order_independent_and_covers_every_part() {
        let ivs = grid();
        for a in &ivs {
            for b in &ivs {
                for c in [Interval::Empty, Interval::constant(1), Interval::top()] {
                    let forward = Interval::join_all([*a, *b, c]);
                    let backward = Interval::join_all([c, *b, *a]);
                    assert_eq!(forward, backward, "{a:?} {b:?} {c:?}");
                    assert!(a.le(forward) && b.le(forward) && c.le(forward));
                }
            }
        }
    }

    #[test]
    fn test_stored_in_keeps_an_interval_inside_the_window() {
        let u8w = Interval::of_kind(IntKind::U8);
        assert_eq!(Interval::range(0, 3).stored_in(u8w), Interval::range(0, 3));
        assert_eq!(Interval::range(0, 255).stored_in(u8w), u8w);
    }

    #[test]
    fn test_stored_in_one_past_the_unsigned_window_is_the_window() {
        let u8w = Interval::of_kind(IntKind::U8);
        assert_eq!(Interval::range(0, 256).stored_in(u8w), u8w);
        assert_eq!(Interval::range(-1, 3).stored_in(u8w), u8w);
    }

    #[test]
    fn test_stored_in_signed_window_edges() {
        let i8w = Interval::of_kind(IntKind::I8);
        assert_eq!(
            Interval::range(-128, 127).stored_in(i8w),
            Interval::range(-128, 127)
        );
        assert_eq!(Interval::range(-129, 0).stored_in(i8w), i8w);
        assert_eq!(Interval::range(0, 128).stored_in(i8w), i8w);
    }

    #[test]
    fn test_stored_in_unbounded_and_bottom_store_is_the_window() {
        let i32w = Interval::of_kind(IntKind::I32);
        assert_eq!(Interval::top().stored_in(i32w), i32w);
        assert_eq!(Interval::range(0, POS_INF).stored_in(i32w), i32w);
        assert_eq!(Interval::Empty.stored_in(i32w), i32w);
    }

    #[test]
    fn test_stored_in_unbounded_window_keeps_an_unbounded_store() {
        assert_eq!(Interval::top().stored_in(Interval::top()), Interval::top());
        assert_eq!(
            Interval::range(0, POS_INF).stored_in(Interval::top()),
            Interval::range(0, POS_INF)
        );
    }

    #[test]
    fn test_stored_in_empty_window_stays_empty() {
        assert_eq!(
            Interval::range(0, 3).stored_in(Interval::Empty),
            Interval::Empty
        );
    }

    /// Soundness against the wrap itself: every concrete value of the store,
    /// wrapped into an 8-bit cell, is inside what `stored_in` answers.
    ///
    /// The endpoints are clamped to the probed range before the wrap arithmetic,
    /// because the infinity sentinels are the extremes of `i128` and are bounds,
    /// not values: a clamped endpoint that falls outside the store is skipped by
    /// the membership test.
    #[test]
    fn test_stored_in_contains_every_wrapped_value_of_the_store() {
        let cells = [
            (Interval::of_kind(IntKind::U8), 256i128, 0i128),
            (Interval::of_kind(IntKind::I8), 256, -128),
        ];
        for (window, span, base) in cells {
            for store in grid() {
                let answer = store.stored_in(window);
                let Interval::Range { lo, hi } = store else {
                    continue;
                };
                for v in [
                    lo.clamp(-600, 600),
                    hi.clamp(-600, 600),
                    0,
                    1,
                    127,
                    128,
                    255,
                    256,
                ] {
                    if !contains(store, v) {
                        continue;
                    }
                    let wrapped = (v - base).rem_euclid(span) + base;
                    assert!(
                        contains(answer, wrapped),
                        "{store:?} into {window:?} -> {answer:?} must contain {wrapped}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_cell_contents_no_stores_is_the_initial_value() {
        let i32w = Interval::of_kind(IntKind::I32);
        assert_eq!(
            Interval::cell_contents(Interval::constant(0), [], i32w),
            Interval::constant(0)
        );
    }

    #[test]
    fn test_cell_contents_joins_initial_with_every_store() {
        let i32w = Interval::of_kind(IntKind::I32);
        assert_eq!(
            Interval::cell_contents(Interval::constant(0), [Interval::range(0, 3)], i32w),
            Interval::range(0, 3)
        );
        assert_eq!(
            Interval::cell_contents(
                Interval::constant(0),
                [Interval::range(2, 3), Interval::range(7, 9)],
                i32w
            ),
            Interval::range(0, 9)
        );
    }

    #[test]
    fn test_cell_contents_one_store_past_the_window_widens_to_the_window() {
        let i32w = Interval::of_kind(IntKind::I32);
        let past = Interval::range(0, i128::from(i32::MAX) + 1);
        assert_eq!(
            Interval::cell_contents(Interval::constant(0), [Interval::range(0, 3), past], i32w),
            i32w
        );
    }

    #[test]
    fn test_cell_contents_unbounded_store_is_the_window_not_top() {
        let u8w = Interval::of_kind(IntKind::U8);
        assert_eq!(
            Interval::cell_contents(Interval::constant(0), [Interval::top()], u8w),
            u8w
        );
    }

    #[test]
    fn test_cell_contents_initial_outside_the_window_widens_to_the_window() {
        let u8w = Interval::of_kind(IntKind::U8);
        assert_eq!(
            Interval::cell_contents(Interval::constant(300), [], u8w),
            u8w
        );
    }

    #[test]
    fn test_stored_contents_no_stores_is_bottom() {
        let i32w = Interval::of_kind(IntKind::I32);
        assert_eq!(Interval::stored_contents([], i32w), Interval::Empty);
    }

    #[test]
    fn test_stored_contents_is_the_join_of_the_stores_alone() {
        let i32w = Interval::of_kind(IntKind::I32);
        assert_eq!(
            Interval::stored_contents([Interval::range(2, 3), Interval::range(7, 9)], i32w),
            Interval::range(2, 9)
        );
    }

    #[test]
    fn test_stored_contents_unbounded_store_is_the_window() {
        let u8w = Interval::of_kind(IntKind::U8);
        assert_eq!(
            Interval::stored_contents([Interval::range(0, 3), Interval::top()], u8w),
            u8w
        );
    }

    #[test]
    fn test_stored_contents_agrees_with_cell_contents_over_a_bottom_initial() {
        let i32w = Interval::of_kind(IntKind::I32);
        for store in grid() {
            let alone = Interval::stored_contents([store], i32w);
            let with_initial = Interval::cell_contents(Interval::constant(0), [store], i32w);
            assert!(alone.le(with_initial), "{store:?}");
        }
    }

    #[test]
    fn test_cell_contents_is_never_bottom_for_a_real_initial_value() {
        let i64w = Interval::of_kind(IntKind::I64);
        for store in grid() {
            let out = Interval::cell_contents(Interval::constant(0), [store], i64w);
            assert!(!out.is_empty(), "{store:?}");
            assert!(Interval::constant(0).le(out));
            assert!(out.le(i64w));
        }
    }
}

//! What a family of independent proofs guarantees together.
//!
//! A relation `hi − lo ≤ c` holds for a set of sites only if **every** site
//! proves it, at the loosest `c` any of them leaves. That fold is stated here
//! once so a consumer cannot get its edges wrong: an empty family guarantees
//! nothing (the vacuous reading would claim `c = i128::MIN`), and one site that
//! relates the pair not at all sinks the whole family.

/// The bound every item guarantees — the **loosest** of them — provided it is
/// within `at_most`.
///
/// `None` when the family is empty, when any item is `None` (that site proves
/// nothing about the pair), or when the loosest bound exceeds `at_most`: a
/// bound the caller has no use for is reported as absent rather than as a
/// number it would have to re-check.
///
/// The items are consumed lazily, so the first `None` stops the walk.
#[must_use]
pub fn loosest_guarantee(
    bounds: impl IntoIterator<Item = Option<i128>>,
    at_most: i128,
) -> Option<i128> {
    let mut loosest: Option<i128> = None;
    for bound in bounds {
        let bound = bound?;
        loosest = Some(loosest.map_or(bound, |so_far| so_far.max(bound)));
    }
    loosest.filter(|c| *c <= at_most)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_an_empty_family_guarantees_nothing() {
        assert_eq!(loosest_guarantee([], 0), None);
        assert_eq!(loosest_guarantee([], i128::MAX), None, "whatever the cap");
    }

    #[test]
    fn test_the_loosest_item_is_the_guarantee() {
        assert_eq!(loosest_guarantee([Some(-3), Some(0)], 0), Some(0));
        assert_eq!(loosest_guarantee([Some(0), Some(-3)], 0), Some(0));
        assert_eq!(
            loosest_guarantee([Some(-3), Some(-5), Some(-4)], 0),
            Some(-3)
        );
    }

    #[test]
    fn test_a_single_item_is_its_own_guarantee_when_within_the_cap() {
        assert_eq!(loosest_guarantee([Some(-1)], 0), Some(-1));
        assert_eq!(loosest_guarantee([Some(0)], 0), Some(0));
        assert_eq!(loosest_guarantee([Some(i128::MIN)], 0), Some(i128::MIN));
    }

    #[test]
    fn test_a_loosest_bound_above_the_cap_is_absent() {
        assert_eq!(loosest_guarantee([Some(1)], 0), None);
        assert_eq!(loosest_guarantee([Some(-3), Some(1)], 0), None);
        assert_eq!(loosest_guarantee([Some(1)], 1), Some(1));
    }

    #[test]
    fn test_one_unrelated_item_sinks_the_family() {
        assert_eq!(loosest_guarantee([Some(-3), None], 0), None);
        assert_eq!(loosest_guarantee([None, Some(-3)], 0), None);
        assert_eq!(loosest_guarantee([None], 0), None);
    }

    #[test]
    fn test_the_walk_stops_at_the_first_unrelated_item() {
        let mut asked = 0;
        let items = [Some(-1), None, Some(-2)]
            .into_iter()
            .inspect(|_| asked += 1);
        assert_eq!(loosest_guarantee(items, 0), None);
        assert_eq!(asked, 2, "the item after the first None is never asked for");
    }

    #[test]
    fn test_loosest_guarantee_over_a_long_family_is_the_maximum_not_the_minimum() {
        let family = (0..1000i128).map(|i| Some(-i));
        assert_eq!(loosest_guarantee(family, 0), Some(0));
    }
}

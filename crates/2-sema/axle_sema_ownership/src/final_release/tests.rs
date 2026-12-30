//! The engine alone: names are letters, storages are numbers, and a path is the
//! order its effects are told in.

use super::{EndCheck, FinalReleases, ReleaseCheck};

type State = FinalReleases<char, u32>;

/// A body that made storage 1 into `a`.
fn made() -> State {
    let mut state = State::at_entry();
    assert_eq!(state.make('a', 1), EndCheck::Settled);
    state
}

fn end_of(state: &State, site: u32) -> Option<EndCheck> {
    state
        .at_end()
        .find(|(made, _)| **made == site)
        .map(|(_, end)| end)
}

#[test]
fn test_final_release_a_storage_released_once_is_settled() {
    let mut state = made();
    assert_eq!(state.release(&'a'), Some(ReleaseCheck::First));
    assert_eq!(end_of(&state, 1), Some(EndCheck::Settled));
}

#[test]
fn test_final_release_a_storage_never_released_is_leaked() {
    assert_eq!(end_of(&made(), 1), Some(EndCheck::Leaked));
}

#[test]
fn test_final_release_a_second_release_is_seen_through_another_name() {
    let mut state = made();
    state.copy('b', &'a');
    assert_eq!(state.release(&'b'), Some(ReleaseCheck::First));
    assert_eq!(state.release(&'a'), Some(ReleaseCheck::Second));
}

#[test]
fn test_final_release_a_storage_handed_over_owes_nothing_and_proves_nothing() {
    let mut state = made();
    state.hand_over(&'a');
    assert_eq!(end_of(&state, 1), Some(EndCheck::Settled));
    assert_eq!(state.release(&'a'), Some(ReleaseCheck::Unproven));
}

/// The flag of a drop flag is not read: both paths stay possible.
#[test]
fn test_final_release_paths_that_disagree_prove_nothing() {
    let mut released = made();
    assert_eq!(released.release(&'a'), Some(ReleaseCheck::First));
    let mut joined = released.join(&made());
    assert_eq!(end_of(&joined, 1), Some(EndCheck::Unproven));
    assert_eq!(joined.release(&'a'), Some(ReleaseCheck::Unproven));
}

#[test]
fn test_final_release_a_storage_made_on_one_path_and_left_is_leaked() {
    let joined = made().join(&State::at_entry());
    assert_eq!(end_of(&joined, 1), Some(EndCheck::Leaked));
}

#[test]
fn test_final_release_released_on_both_paths_then_again_is_a_second_release() {
    let mut left = made();
    assert_eq!(left.release(&'a'), Some(ReleaseCheck::First));
    let mut joined = left.join(&left.clone());
    assert_eq!(joined.release(&'a'), Some(ReleaseCheck::Second));
}

#[test]
fn test_final_release_a_name_that_may_hold_two_storages_accuses_neither() {
    let mut other = State::at_entry();
    assert_eq!(other.make('a', 2), EndCheck::Settled);
    let mut joined = made().join(&other);
    assert_eq!(joined.release(&'a'), Some(ReleaseCheck::Unproven));
    assert_eq!(end_of(&joined, 1), Some(EndCheck::Unproven));
    assert_eq!(end_of(&joined, 2), Some(EndCheck::Unproven));
}

/// One path emptied `a`; the storage is still `b`'s to release there.
#[test]
fn test_final_release_a_name_one_path_emptied_releases_nothing_for_certain() {
    let mut both = made();
    both.copy('b', &'a');
    let mut emptied = both.clone();
    emptied.clear(&'a');

    for mut joined in [both.join(&emptied), emptied.join(&both)] {
        assert_eq!(joined.release(&'a'), Some(ReleaseCheck::Unproven));
        assert_eq!(joined.release(&'b'), Some(ReleaseCheck::Unproven));
        assert_eq!(end_of(&joined, 1), Some(EndCheck::Settled));
    }
}

#[test]
fn test_final_release_a_storage_made_again_before_its_release_is_leaked() {
    let mut state = made();
    assert_eq!(state.make('a', 1), EndCheck::Leaked);
    assert_eq!(state.release(&'a'), Some(ReleaseCheck::First));
    assert_eq!(state.make('a', 1), EndCheck::Settled);
}

/// The reclaim shape: the old value is kept under a second name, replaced, then
/// released.
#[test]
fn test_final_release_a_snapshot_releases_the_value_a_store_displaced() {
    let mut state = made();
    state.copy('o', &'a');
    assert_eq!(state.make('a', 2), EndCheck::Settled);
    assert_eq!(state.release(&'o'), Some(ReleaseCheck::First));
    assert_eq!(state.release(&'a'), Some(ReleaseCheck::First));
}

#[test]
fn test_final_release_a_name_nothing_was_made_into_is_not_followed() {
    let mut state = made();
    state.clear(&'a');
    assert_eq!(state.release(&'a'), None);
    assert_eq!(state.release(&'z'), None);
    assert_eq!(end_of(&state, 1), Some(EndCheck::Leaked));
}

#[test]
fn test_final_release_join_climbs_and_an_unreached_point_adds_nothing() {
    let (left, right) = (made(), State::at_entry());
    let joined = left.join(&right);
    assert!(left.is_within(&joined) && right.is_within(&joined));
    assert!(!joined.is_within(&left));
    assert_eq!(left.join(&State::unreached()), left);
    assert_eq!(State::unreached().join(&left), left);
}

//! Tests for `InlineSlots::value_release`: the release of the value at the bottom of
//! any number of `T[N][M]` rows, which is the one a release of the array repeats.

use super::*;
use crate::ids::TypeId;
use crate::ty::HirType;

const SLOT_COUNT: u64 = 3;
const ELEMENT_OWNER: TypeId = TypeId::new(7);

fn values_of(release: ArrayElementCleanup) -> InlineSlots {
    InlineSlots {
        element: HirType::I32,
        count: SLOT_COUNT,
        content: SlotContent::Value(release),
    }
}

fn row_of(inner: InlineSlots) -> InlineSlots {
    InlineSlots {
        element: HirType::I32,
        count: SLOT_COUNT,
        content: SlotContent::Row(Box::new(inner)),
    }
}

#[test]
fn test_value_release_of_a_flat_array_is_the_release_of_its_slots() {
    let slots = values_of(ArrayElementCleanup::FreeString);
    assert_eq!(slots.value_release(), &ArrayElementCleanup::FreeString);
}

#[test]
fn test_value_release_of_a_row_is_the_release_of_the_row_values() {
    let slots = row_of(values_of(ArrayElementCleanup::FreeString));
    assert_eq!(slots.value_release(), &ArrayElementCleanup::FreeString);
}

#[test]
fn test_value_release_two_rows_down_is_still_the_innermost_value() {
    let release = ArrayElementCleanup::DtorThenFree(ELEMENT_OWNER);
    let slots = row_of(row_of(values_of(release.clone())));
    assert_eq!(slots.value_release(), &release);
}

/// A value that owes nothing keeps its answer through the rows around it.
#[test]
fn test_value_release_of_rows_over_an_empty_value_is_none() {
    let slots = row_of(row_of(values_of(ArrayElementCleanup::None)));
    assert_eq!(slots.value_release(), &ArrayElementCleanup::None);
}

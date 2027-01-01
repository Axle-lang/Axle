//! Where the storage a value names came from, and so whether whoever receives
//! the value may release it.
//!
//! Every reader of ownership starts from this question: the release of a `let`,
//! the store that moves a value into a slot, the field a literal takes over, the
//! result a function hands its caller. [`StorageProvenance`] is the one answer
//! they share. A value made of parts and a value chosen among several are worth
//! what the parts and the choices are worth ([`StorageProvenance::of_parts`],
//! [`StorageProvenance::of_choices`]).
//!
//! # Three questions, three views
//!
//! Receiving a value is not one position. A binding files one release plan ahead
//! of time, a part is released with the value around it, and a slot may receive
//! nothing at all:
//!
//! | View | Asked by |
//! |---|---|
//! | [`owes_a_release`](StorageProvenance::owes_a_release) | a binding, a caller, a task |
//! | [`moves_in`](StorageProvenance::moves_in) | a store into a slot, a rebound name |
//! | [`becomes_a_part`](StorageProvenance::becomes_a_part) | a field of a literal, a payload of an enum |
//!
//! # Which way it errs
//!
//! Towards [`StorageProvenance::Unproven`], which costs a leak. A wrong claim
//! releases storage its real owner releases again.

/// What the evaluation of a value says about the storage it names.
#[must_use = "a dropped provenance is an ownership question left unanswered"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageProvenance {
    /// Storage obtained by evaluating the value: nothing else names it.
    Made(MadeShape),
    /// Storage somebody else obtained and gave up with the value: a callee
    /// proven to hand its result over, an `own` parameter, a temp read once.
    HandedOver,
    /// A reference released through a count or an environment's teardown.
    Counted,
    /// Storage the frame reclaims by itself.
    FrameResident,
    /// Storage nobody obtained and nobody releases: a string literal.
    Static,
    /// No storage at all: `null`, a scalar, a branch that leaves.
    Nothing,
    /// Nothing says the receiver would be the only holder.
    Unproven(UnprovenStorage),
}

/// The shape of storage obtained by evaluating a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MadeShape {
    /// One heap object.
    Object,
    /// An array, made at one site.
    Array,
    /// An array one of several branches provides. An array's tier is routed per
    /// site, so no plan filed ahead of time is right for every branch; the release
    /// of a slot is, which reads the header of the array it finds.
    ChosenArray,
    /// A `string`, joined at one site.
    Text,
    /// A `string` one of several branches provides, and one of them may be text of
    /// the program image, which no release may touch.
    ChosenText,
    /// A value lying in the slot that receives it, every part of which was
    /// obtained with it.
    Value,
}

/// Why a value is not known to leave its receiver the only holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnprovenStorage {
    /// A read of storage that already existed: a name, a field, a slot.
    ExistingStorage,
    /// A call whose callee may return an alias of an argument or of a field.
    CalleeMayAlias,
    /// A launch, or a wait nothing proves to hand its value over.
    ResultOfLaunch,
    /// A value one part of which belongs to somebody else.
    BorrowedPart,
    /// A choice some branches of which give up their storage and others do not:
    /// only the branch that ran says who releases it.
    SomeBranchesBorrow,
    /// A choice between storage released by different means.
    MixedReleases,
}

impl StorageProvenance {
    /// A read of storage that already had an owner.
    pub const EXISTING: Self = Self::Unproven(UnprovenStorage::ExistingStorage);

    /// The provenance of a value made of `parts`, which releasing it releases.
    ///
    /// One borrowed part refuses the whole: the release would free what that
    /// part's real owner frees again.
    pub fn of_parts(parts: impl IntoIterator<Item = Self>) -> Self {
        let mut whole = Self::Made(MadeShape::Value);
        for part in parts {
            match part {
                Self::HandedOver => whole = Self::HandedOver,
                Self::Made(_) | Self::Static | Self::Nothing => {}
                Self::Counted | Self::FrameResident | Self::Unproven(_) => {
                    return Self::Unproven(UnprovenStorage::BorrowedPart)
                }
            }
        }
        whole
    }

    /// The provenance of a value that is one of `choices`.
    pub fn of_choices(choices: impl IntoIterator<Item = Self>) -> Self {
        choices
            .into_iter()
            .map(Self::as_a_choice)
            .fold(Self::Nothing, Self::or)
    }

    /// An array or a text loses its one release plan as soon as it is one of several.
    fn as_a_choice(self) -> Self {
        match self {
            Self::Made(MadeShape::Array) => Self::Made(MadeShape::ChosenArray),
            Self::Made(MadeShape::Text) => Self::Made(MadeShape::ChosenText),
            Self::Made(
                MadeShape::Object
                | MadeShape::Value
                | MadeShape::ChosenArray
                | MadeShape::ChosenText,
            )
            | Self::HandedOver
            | Self::Counted
            | Self::FrameResident
            | Self::Static
            | Self::Nothing
            | Self::Unproven(_) => self,
        }
    }

    /// What the value is when either `self` or `other` provides it. Commutative
    /// and associative, with [`StorageProvenance::Nothing`] as the neutral
    /// choice.
    fn or(self, other: Self) -> Self {
        const SPLIT: StorageProvenance =
            StorageProvenance::Unproven(UnprovenStorage::SomeBranchesBorrow);
        const MIXED: StorageProvenance =
            StorageProvenance::Unproven(UnprovenStorage::MixedReleases);
        const ARRAY: StorageProvenance = StorageProvenance::Made(MadeShape::ChosenArray);
        const TEXT: StorageProvenance = StorageProvenance::Made(MadeShape::ChosenText);

        match (self, other) {
            (same, twin) if same == twin => same,
            (Self::Nothing, value) | (value, Self::Nothing) => value,

            (SPLIT, _) | (_, SPLIT) => SPLIT,
            (Self::Unproven(_), owned) | (owned, Self::Unproven(_)) if owned.is_given_up() => SPLIT,
            (Self::Unproven(_), _) | (_, Self::Unproven(_)) => MIXED,

            (Self::Counted | Self::FrameResident, _) | (_, Self::Counted | Self::FrameResident) => {
                MIXED
            }
            (TEXT | Self::Static, _) | (_, TEXT | Self::Static) => TEXT,
            (ARRAY, _) | (_, ARRAY) => ARRAY,
            (Self::Made(_) | Self::HandedOver, Self::Made(_) | Self::HandedOver) => {
                Self::HandedOver
            }
        }
    }

    /// `true` when whoever held the storage no longer does.
    fn is_given_up(self) -> bool {
        matches!(self, Self::Made(_) | Self::HandedOver)
    }

    /// `true` when evaluating the value obtained its storage, in one shape a
    /// single release can serve.
    #[must_use]
    pub fn made_here(self) -> bool {
        matches!(
            self,
            Self::Made(MadeShape::Object | MadeShape::Array | MadeShape::Text | MadeShape::Value)
        )
    }

    /// `true` when whoever receives the value is its only holder, and owes the
    /// one release that serves it.
    #[must_use]
    pub fn owes_a_release(self) -> bool {
        self.made_here() || matches!(self, Self::HandedOver)
    }

    /// `true` when the storage may be another holder's already: a read of it, a
    /// call that may answer with an alias, a choice one branch of which is either.
    ///
    /// Not the opposite of [`owes_a_release`](Self::owes_a_release): a counted
    /// reference or a frame object is nobody else's, and is released by other
    /// means.
    #[must_use]
    pub fn may_have_another_holder(self) -> bool {
        matches!(
            self,
            Self::Unproven(
                UnprovenStorage::ExistingStorage
                    | UnprovenStorage::CalleeMayAlias
                    | UnprovenStorage::SomeBranchesBorrow
            )
        )
    }

    /// `true` when a slot that receives the value becomes its only holder, or
    /// is left empty by it. An array chosen among several qualifies: the slot is
    /// released by the header of what it holds, not by the site that made it.
    #[must_use]
    pub fn moves_in(self) -> bool {
        let is_released_by_its_header = matches!(self, Self::Made(MadeShape::ChosenArray));
        self.owes_a_release() || is_released_by_its_header || matches!(self, Self::Nothing)
    }

    /// `true` when a literal that receives the value as a part becomes its only
    /// holder. Text of the image qualifies here and in no slot: what a literal
    /// carries is released by the analysis of its field.
    #[must_use]
    pub fn becomes_a_part(self) -> bool {
        self.is_given_up() || matches!(self, Self::Static | Self::Nothing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OBJECT: StorageProvenance = StorageProvenance::Made(MadeShape::Object);
    const ARRAY: StorageProvenance = StorageProvenance::Made(MadeShape::Array);
    const CHOSEN_ARRAY: StorageProvenance = StorageProvenance::Made(MadeShape::ChosenArray);
    const TEXT: StorageProvenance = StorageProvenance::Made(MadeShape::Text);
    const CHOSEN_TEXT: StorageProvenance = StorageProvenance::Made(MadeShape::ChosenText);
    const VALUE: StorageProvenance = StorageProvenance::Made(MadeShape::Value);

    /// Every answer, one of each reason included.
    const ALL: [StorageProvenance; 17] = [
        OBJECT,
        ARRAY,
        CHOSEN_ARRAY,
        TEXT,
        CHOSEN_TEXT,
        VALUE,
        StorageProvenance::HandedOver,
        StorageProvenance::Counted,
        StorageProvenance::FrameResident,
        StorageProvenance::Static,
        StorageProvenance::Nothing,
        StorageProvenance::EXISTING,
        StorageProvenance::Unproven(UnprovenStorage::CalleeMayAlias),
        StorageProvenance::Unproven(UnprovenStorage::ResultOfLaunch),
        StorageProvenance::Unproven(UnprovenStorage::BorrowedPart),
        StorageProvenance::Unproven(UnprovenStorage::SomeBranchesBorrow),
        StorageProvenance::Unproven(UnprovenStorage::MixedReleases),
    ];

    #[test]
    fn test_no_value_owes_a_release_and_may_have_another_holder() {
        for value in ALL {
            assert!(
                !(value.owes_a_release() && value.may_have_another_holder()),
                "{value:?}"
            );
        }
        assert!(StorageProvenance::EXISTING.may_have_another_holder());
        let others = [
            StorageProvenance::Counted,
            StorageProvenance::FrameResident,
            StorageProvenance::Nothing,
        ];
        for released_otherwise in others {
            assert!(!released_otherwise.may_have_another_holder());
        }
    }

    #[test]
    fn test_choices_do_not_depend_on_their_order() {
        for a in ALL {
            for b in ALL {
                assert_eq!(
                    StorageProvenance::of_choices([a, b]),
                    StorageProvenance::of_choices([b, a]),
                    "{a:?} and {b:?}"
                );
            }
        }
    }

    #[test]
    fn test_nested_choices_answer_as_flat_ones_on_whether_they_move_in() {
        for a in ALL {
            for b in ALL {
                for c in ALL {
                    let flat = StorageProvenance::of_choices([a, b, c]);
                    let nested =
                        StorageProvenance::of_choices([a, StorageProvenance::of_choices([b, c])]);
                    assert_eq!(flat.moves_in(), nested.moves_in(), "{a:?} {b:?} {c:?}");
                    assert_eq!(
                        flat.becomes_a_part(),
                        nested.becomes_a_part(),
                        "{a:?} {b:?} {c:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_one_unproven_choice_is_never_released() {
        for unproven in ALL.into_iter().filter(|p| !p.becomes_a_part()) {
            for other in ALL {
                let choice = StorageProvenance::of_choices([other, unproven]);
                assert!(!choice.moves_in(), "{other:?} or {unproven:?}");
                assert!(!choice.becomes_a_part(), "{other:?} or {unproven:?}");
            }
        }
    }

    #[test]
    fn test_one_part_that_is_not_given_up_refuses_the_whole() {
        for part in ALL.into_iter().filter(|p| !p.becomes_a_part()) {
            let whole = StorageProvenance::of_parts([OBJECT, part, ARRAY]);
            assert_eq!(
                whole,
                StorageProvenance::Unproven(UnprovenStorage::BorrowedPart),
                "{part:?}"
            );
        }
    }

    #[test]
    fn test_parts_given_up_make_a_value_that_moves_in() {
        for part in ALL.into_iter().filter(|p| p.becomes_a_part()) {
            assert!(StorageProvenance::of_parts([part]).moves_in(), "{part:?}");
        }
    }

    #[test]
    fn test_a_value_without_parts_is_made_here() {
        assert_eq!(StorageProvenance::of_parts([]), VALUE);
    }

    #[test]
    fn test_a_value_holding_a_handed_over_part_was_not_all_made_here() {
        let whole = StorageProvenance::of_parts([OBJECT, StorageProvenance::HandedOver]);
        assert_eq!(whole, StorageProvenance::HandedOver);
    }

    #[test]
    fn test_an_array_chosen_among_several_is_released_by_a_slot_and_by_no_name() {
        let others = [
            ARRAY,
            CHOSEN_ARRAY,
            StorageProvenance::HandedOver,
            StorageProvenance::Nothing,
        ];
        for other in others {
            let choice = StorageProvenance::of_choices([other, ARRAY]);
            assert_eq!(choice, CHOSEN_ARRAY, "{other:?}");
            assert!(choice.moves_in(), "{other:?}");
            assert!(choice.becomes_a_part(), "{other:?}");
            assert!(!choice.owes_a_release(), "{other:?}");
        }
    }

    /// Releasing a slot that holds text of the image would free the image.
    #[test]
    fn test_a_text_chosen_among_several_is_released_by_no_slot() {
        let others = [
            TEXT,
            CHOSEN_TEXT,
            StorageProvenance::HandedOver,
            StorageProvenance::Static,
            StorageProvenance::Nothing,
        ];
        for other in others {
            let choice = StorageProvenance::of_choices([other, TEXT]);
            assert_eq!(choice, CHOSEN_TEXT, "{other:?}");
            assert!(!choice.moves_in(), "{other:?}");
            assert!(choice.becomes_a_part(), "{other:?}");
            assert!(!choice.owes_a_release(), "{other:?}");
        }
    }

    #[test]
    fn test_a_choice_that_may_be_text_of_the_image_is_released_by_no_slot() {
        for other in ALL {
            let choice = StorageProvenance::of_choices([StorageProvenance::Static, other]);
            let holds_nothing_to_release = choice == StorageProvenance::Nothing;
            assert!(!choice.moves_in() || holds_nothing_to_release, "{other:?}");
        }
    }

    #[test]
    fn test_objects_and_values_chosen_among_themselves_keep_their_shape() {
        assert_eq!(StorageProvenance::of_choices([OBJECT, OBJECT]), OBJECT);
        assert_eq!(StorageProvenance::of_choices([VALUE, VALUE]), VALUE);
        assert_eq!(
            StorageProvenance::of_choices([StorageProvenance::Nothing, OBJECT]),
            OBJECT
        );
    }

    #[test]
    fn test_a_choice_of_nothing_holds_nothing() {
        let choice =
            StorageProvenance::of_choices([StorageProvenance::Nothing, StorageProvenance::Nothing]);
        assert_eq!(choice, StorageProvenance::Nothing);
        assert!(!choice.made_here());
    }

    #[test]
    fn test_a_choice_between_an_owned_and_a_borrowed_branch_says_so() {
        for owned in [OBJECT, VALUE, ARRAY, TEXT, StorageProvenance::HandedOver] {
            assert_eq!(
                StorageProvenance::of_choices([owned, StorageProvenance::EXISTING]),
                StorageProvenance::Unproven(UnprovenStorage::SomeBranchesBorrow),
                "{owned:?}"
            );
        }
    }

    #[test]
    fn test_counted_and_frame_storage_belong_to_no_receiver() {
        for provenance in [StorageProvenance::Counted, StorageProvenance::FrameResident] {
            assert!(!provenance.moves_in());
            assert!(!provenance.becomes_a_part());
        }
    }
}

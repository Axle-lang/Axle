//! The set of exception classes a body can let out, as one value.
//!
//! Indexed on [`HirProgram::errors`](crate::HirProgram::errors) — the program's
//! dense ranks for its exception classes — so a set is a bit per rank and the
//! common program fits one word. That is the whole point of the type: an
//! escaping set is read by the passes that decide what a raising site emits,
//! and a `HashSet<TypeId>` there would allocate per function and hash per
//! question where a single `and` answers.
//!
//! Over 64 classes the value widens to a boxed slice. It stays correct — the
//! alternative, saturating at 64, would silently drop a class, and a dropped
//! class is an exception that reaches no handler — and it stays rare, because a
//! program with more than 64 exception classes in flight is not the common one.

use crate::ids::TypeId;

/// The exception classes that can escape a body, indexed on
/// [`crate::HirProgram::errors`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ErrorMask {
    bits: MaskBits,
    /// An escape no class names at compile time (`Thread.join`'s re-stash, an
    /// opaque target, a refused `spawn`): a kind of escape, so no rank.
    unnamed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum MaskBits {
    #[default]
    Empty,
    Inline(u64),
    Wide(Box<[u64]>),
}

impl ErrorMask {
    /// A mask holding exactly `rank`.
    pub fn of(rank: u32) -> ErrorMask {
        let mut mask = ErrorMask::default();
        mask.insert(rank);
        mask
    }

    /// A mask holding only the unnamed escape.
    pub fn unnamed() -> ErrorMask {
        ErrorMask {
            bits: MaskBits::Empty,
            unnamed: true,
        }
    }

    /// Whether the set carries the escape no class names.
    pub fn has_unnamed(&self) -> bool {
        self.unnamed
    }

    /// Add the unnamed escape.
    pub fn mark_unnamed(&mut self) {
        self.unnamed = true;
    }

    /// Nothing can escape: no rank and no unnamed escape.
    pub fn is_empty(&self) -> bool {
        !self.unnamed && self.len() == 0
    }

    /// Whether `rank` is in the set.
    pub fn contains(&self, rank: u32) -> bool {
        let (word, bit) = (rank as usize / 64, rank % 64);
        match &self.bits {
            MaskBits::Empty => false,
            MaskBits::Inline(bits) => word == 0 && bits & (1u64 << bit) != 0,
            MaskBits::Wide(words) => words.get(word).is_some_and(|w| w & (1u64 << bit) != 0),
        }
    }

    /// Add `rank`, widening the storage past the first word when it must.
    pub fn insert(&mut self, rank: u32) {
        let (word, bit) = (rank as usize / 64, rank % 64);
        match (&mut self.bits, word) {
            (MaskBits::Inline(bits), 0) => *bits |= 1u64 << bit,
            (MaskBits::Empty, 0) => {
                self.bits = MaskBits::Inline(1u64 << bit);
            }
            (MaskBits::Empty | MaskBits::Inline(_), _) => {
                let mut words = vec![0u64; word + 1];
                if let MaskBits::Inline(bits) = &self.bits {
                    words[0] = *bits;
                }
                words[word] |= 1u64 << bit;
                self.bits = MaskBits::Wide(words.into_boxed_slice());
            }
            (MaskBits::Wide(words), _) => {
                if words.len() <= word {
                    let mut grown = words.to_vec();
                    grown.resize(word + 1, 0);
                    *words = grown.into_boxed_slice();
                }
                words[word] |= 1u64 << bit;
            }
        }
    }

    /// Every rank, ascending — the order a `switch` wants.
    pub fn ranks(&self) -> impl Iterator<Item = u32> + '_ {
        self.words().iter().enumerate().flat_map(|(word, bits)| {
            (0..64)
                .filter(move |bit| bits & (1u64 << bit) != 0)
                .map(move |bit| (word * 64 + bit) as u32)
        })
    }

    /// How many ranks the set holds (the unnamed escape is not a rank).
    pub fn len(&self) -> usize {
        self.words().iter().map(|w| w.count_ones() as usize).sum()
    }

    /// Every rank of `self` is also in `other` — the coverage a `try` tests.
    pub fn is_subset_of(&self, other: &ErrorMask) -> bool {
        (!self.unnamed || other.unnamed)
            && self
                .words()
                .iter()
                .enumerate()
                .all(|(word, bits)| other.words().get(word).is_some_and(|o| bits & !o == 0))
    }

    /// The ranks of `self` that `other` does not hold, with the unnamed escape
    /// kept unless `other` carries it too.
    pub fn difference(&self, other: &ErrorMask) -> ErrorMask {
        let mut left = ErrorMask::default();
        for rank in self.ranks().filter(|rank| !other.contains(*rank)) {
            left.insert(rank);
        }
        if self.unnamed && !other.unnamed {
            left.mark_unnamed();
        }
        left
    }

    /// Join `other` into `self`, the unnamed escape included.
    pub fn union_assign(&mut self, other: &ErrorMask) {
        self.unnamed |= other.unnamed;
        for rank in other.ranks() {
            self.insert(rank);
        }
    }

    fn words(&self) -> &[u64] {
        match &self.bits {
            MaskBits::Empty => &[],
            MaskBits::Inline(bits) => std::slice::from_ref(bits),
            MaskBits::Wide(words) => words,
        }
    }
}

/// Class → rank, dense, in the order `error_numbering` chose.
#[derive(Debug, Clone, Default)]
pub struct ErrorRanks {
    index: std::collections::HashMap<TypeId, u32>,
    order: Vec<TypeId>,
}

impl ErrorRanks {
    /// Number `classes` in iteration order.
    pub fn of(classes: impl IntoIterator<Item = TypeId>) -> ErrorRanks {
        let mut ranks = ErrorRanks::default();
        for class in classes {
            ranks.intern(class);
        }
        ranks
    }

    /// The rank of `class`, assigning the next one when it has none.
    pub fn intern(&mut self, class: TypeId) -> u32 {
        if let Some(rank) = self.index.get(&class) {
            return *rank;
        }
        let rank = self.order.len() as u32;
        self.order.push(class);
        self.index.insert(class, rank);
        rank
    }

    /// The rank of `class`, or `None` when the program did not number it.
    pub fn rank_of(&self, class: TypeId) -> Option<u32> {
        self.index.get(&class).copied()
    }

    /// The class holding `rank`.
    pub fn class_at(&self, rank: u32) -> Option<TypeId> {
        self.order.get(rank as usize).copied()
    }

    /// How many classes are numbered.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Whether no class is numbered.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mask_is_empty_until_something_is_inserted() {
        let mut mask = ErrorMask::default();
        assert!(mask.is_empty());
        assert!(!mask.contains(3));
        mask.insert(3);
        assert!(!mask.is_empty() && mask.contains(3) && !mask.contains(4));
        assert_eq!(mask.ranks().collect::<Vec<_>>(), vec![3]);
    }

    #[test]
    fn a_rank_past_the_first_word_widens_and_survives() {
        let mut mask = ErrorMask::of(0);
        mask.insert(64);
        mask.insert(200);
        assert!(mask.contains(0) && mask.contains(64) && mask.contains(200));
        assert!(!mask.contains(63) && !mask.contains(199));
        assert_eq!(mask.ranks().collect::<Vec<_>>(), vec![0, 64, 200]);
    }

    #[test]
    fn subset_and_union_answer_the_coverage_question() {
        let mut small = ErrorMask::of(1);
        let mut large = ErrorMask::of(1);
        large.insert(9);
        assert!(small.is_subset_of(&large) && !large.is_subset_of(&small));
        small.union_assign(&large);
        assert!(large.is_subset_of(&small));
    }

    /// The unnamed escape is carried by union and respected by subset — a
    /// handler that names every class still misses it.
    #[test]
    fn the_unnamed_escape_survives_joining_and_gates_the_subset_test() {
        let named = ErrorMask::of(4);
        let mut both = named.clone();
        both.union_assign(&ErrorMask::unnamed());
        assert!(both.has_unnamed());
        assert!(!both.is_subset_of(&named));
        assert!(!both.is_empty());
    }

    #[test]
    fn a_mask_widened_in_place_keeps_growing() {
        let mut mask = ErrorMask::of(70);
        mask.insert(300);
        mask.insert(1);
        assert_eq!(mask.ranks().collect::<Vec<_>>(), vec![1, 70, 300]);
        assert_eq!(mask.len(), 3);
        assert!(!mask.contains(10_000));
    }

    #[test]
    fn inserting_the_same_rank_twice_changes_nothing() {
        let mut mask = ErrorMask::of(5);
        let once = mask.clone();
        mask.insert(5);
        assert_eq!(mask, once);
    }

    #[test]
    fn the_empty_mask_is_a_subset_of_everything_and_holds_no_unnamed() {
        let empty = ErrorMask::default();
        assert!(empty.is_subset_of(&ErrorMask::of(2)));
        assert!(empty.is_subset_of(&empty));
        assert!(!empty.has_unnamed());
        assert!(!ErrorMask::of(2).is_subset_of(&empty));
    }

    #[test]
    fn a_wide_mask_is_a_subset_only_when_every_word_fits() {
        let mut wide = ErrorMask::of(1);
        wide.insert(130);
        let mut other = ErrorMask::of(1);
        assert!(!wide.is_subset_of(&other));
        other.insert(130);
        assert!(wide.is_subset_of(&other));
    }

    #[test]
    fn union_with_a_wide_mask_widens_the_receiver() {
        let mut small = ErrorMask::of(0);
        let mut wide = ErrorMask::of(0);
        wide.insert(99);
        small.union_assign(&wide);
        assert!(small.contains(99) && small.contains(0));
    }

    #[test]
    fn difference_keeps_only_what_the_other_side_lacks() {
        let mut a = ErrorMask::of(1);
        a.insert(70);
        a.insert(3);
        let mut b = ErrorMask::of(3);
        b.insert(200);
        let left = a.difference(&b);
        assert_eq!(left.ranks().collect::<Vec<_>>(), vec![1, 70]);
        assert!(a.difference(&a).is_empty());
        assert_eq!(ErrorMask::default().difference(&a), ErrorMask::default());
    }

    #[test]
    fn difference_keeps_the_unnamed_escape_a_clause_cannot_cover() {
        let mut a = ErrorMask::of(1);
        a.mark_unnamed();
        assert!(a.difference(&ErrorMask::of(1)).has_unnamed());
        assert!(!a.difference(&ErrorMask::unnamed()).has_unnamed());
    }

    #[test]
    fn an_unnamed_only_mask_is_not_empty_and_holds_no_rank() {
        let m = ErrorMask::unnamed();
        assert!(!m.is_empty() && m.ranks().next().is_none());
        assert_eq!(m.len(), 0);
    }

    #[test]
    fn ranks_of_classes_follow_the_iteration_order_and_skip_repeats() {
        let ranks = ErrorRanks::of([TypeId::new(4), TypeId::new(2), TypeId::new(4)]);
        assert_eq!(ranks.len(), 2);
        assert_eq!(ranks.rank_of(TypeId::new(2)), Some(1));
        assert_eq!(ranks.rank_of(TypeId::new(9)), None);
        assert_eq!(ranks.class_at(7), None);
        assert!(ErrorRanks::default().is_empty());
    }

    #[test]
    fn ranks_are_dense_and_stable_per_class() {
        let mut ranks = ErrorRanks::default();
        assert_eq!(ranks.intern(TypeId::new(7)), 0);
        assert_eq!(ranks.intern(TypeId::new(9)), 1);
        assert_eq!(ranks.intern(TypeId::new(7)), 0);
        assert_eq!(ranks.class_at(1), Some(TypeId::new(9)));
    }
}

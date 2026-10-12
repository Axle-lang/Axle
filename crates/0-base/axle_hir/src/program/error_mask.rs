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

    pub fn has_unnamed(&self) -> bool {
        self.unnamed
    }

    pub fn mark_unnamed(&mut self) {
        self.unnamed = true;
    }

    pub fn is_empty(&self) -> bool {
        !self.unnamed && self.len() == 0
    }

    pub fn contains(&self, rank: u32) -> bool {
        let (word, bit) = (rank as usize / 64, rank % 64);
        match &self.bits {
            MaskBits::Empty => false,
            MaskBits::Inline(bits) => word == 0 && bits & (1u64 << bit) != 0,
            MaskBits::Wide(words) => words.get(word).is_some_and(|w| w & (1u64 << bit) != 0),
        }
    }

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

    pub fn rank_of(&self, class: TypeId) -> Option<u32> {
        self.index.get(&class).copied()
    }

    pub fn class_at(&self, rank: u32) -> Option<TypeId> {
        self.order.get(rank as usize).copied()
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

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
    fn ranks_are_dense_and_stable_per_class() {
        let mut ranks = ErrorRanks::default();
        assert_eq!(ranks.intern(TypeId::new(7)), 0);
        assert_eq!(ranks.intern(TypeId::new(9)), 1);
        assert_eq!(ranks.intern(TypeId::new(7)), 0);
        assert_eq!(ranks.class_at(1), Some(TypeId::new(9)));
    }
}

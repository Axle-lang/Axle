//! The set of exception classes a body can let out, as one value.
//!
//! Indexed on [`HirProgram::error_order`](crate::HirProgram::error_order) — the
//! program's dense ranks for its exception classes — so a set is a bit per rank
//! and the common program fits one word. That is the whole point of the type:
//! an escaping set is read at every call site by the passes that decide what a
//! site emits, and a `HashSet<TypeId>` there would allocate per function and
//! compare by hashing where a single `and` answers.
//!
//! Over 64 classes the value widens to a boxed slice. It stays correct — the
//! alternative, saturating at 64, would silently drop a class and that is an
//! exception that reaches no handler — and it stays rare, because a program
//! with more than 64 exception classes in flight pays one allocation per
//! function that carries an escaping set.

use crate::ids::TypeId;

/// The exception classes that can escape a body, as a set of dense ranks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ErrorMask {
    /// Every rank below 64 — the answer for any program that declares no more
    /// exception classes than fit a word, which is nearly all of them.
    #[default]
    Empty,
    /// One bit per rank, no allocation.
    Inline(u64),
    /// More than 64 classes: one word per 64 ranks.
    Wide(Box<[u64]>),
}

impl ErrorMask {
    /// A mask holding exactly `rank`.
    pub fn of(rank: u32) -> ErrorMask {
        let mut mask = ErrorMask::Empty;
        mask.insert(rank);
        mask
    }

    pub fn is_empty(&self) -> bool {
        match self {
            ErrorMask::Empty => true,
            ErrorMask::Inline(bits) => *bits == 0,
            ErrorMask::Wide(words) => words.iter().all(|w| *w == 0),
        }
    }

    pub fn contains(&self, rank: u32) -> bool {
        let (word, bit) = (rank as usize / 64, rank % 64);
        match self {
            ErrorMask::Empty => false,
            ErrorMask::Inline(bits) => word == 0 && bits & (1u64 << bit) != 0,
            ErrorMask::Wide(words) => words.get(word).is_some_and(|w| w & (1u64 << bit) != 0),
        }
    }

    /// Add `rank`, widening past 64 bits when it does not fit a word.
    pub fn insert(&mut self, rank: u32) {
        let (word, bit) = (rank as usize / 64, rank % 64);
        match self {
            ErrorMask::Empty | ErrorMask::Inline(_) if word == 0 => {
                let bits = match self {
                    ErrorMask::Inline(bits) => *bits,
                    _ => 0,
                };
                *self = ErrorMask::Inline(bits | (1u64 << bit));
            }
            ErrorMask::Empty | ErrorMask::Inline(_) => {
                let inline = match self {
                    ErrorMask::Inline(bits) => *bits,
                    _ => 0,
                };
                let mut words = vec![0u64; word + 1];
                words[0] = inline;
                words[word] |= 1u64 << bit;
                *self = ErrorMask::Wide(words.into_boxed_slice());
            }
            ErrorMask::Wide(words) => {
                if words.len() <= word {
                    let mut grown = words.to_vec();
                    grown.resize(word + 1, 0);
                    *words = grown.into_boxed_slice();
                }
                words[word] |= 1u64 << bit;
            }
        }
    }

    /// Every rank in the set, ascending — the order a `switch` wants.
    pub fn ranks(&self) -> impl Iterator<Item = u32> + '_ {
        let words: &[u64] = match self {
            ErrorMask::Empty => &[],
            ErrorMask::Inline(bits) => std::slice::from_ref(bits),
            ErrorMask::Wide(words) => words,
        };
        words.iter().enumerate().flat_map(|(word, bits)| {
            (0..64)
                .filter(move |bit| bits & (1u64 << bit) != 0)
                .map(move |bit| (word * 64 + bit) as u32)
        })
    }

    /// The number of ranks in the set.
    pub fn len(&self) -> usize {
        match self {
            ErrorMask::Empty => 0,
            ErrorMask::Inline(bits) => bits.count_ones() as usize,
            ErrorMask::Wide(words) => words.iter().map(|w| w.count_ones() as usize).sum(),
        }
    }

    /// `true` when every rank of `self` is also in `other` — the subset test a
    /// handler's coverage is decided by.
    pub fn is_subset_of(&self, other: &ErrorMask) -> bool {
        let (mine, theirs): (&[u64], &[u64]) = (self.words(), other.words());
        mine.iter()
            .enumerate()
            .all(|(word, bits)| theirs.get(word).is_some_and(|o| bits & !o == 0))
    }

    /// Union `other` into `self`.
    pub fn union_assign(&mut self, other: &ErrorMask) {
        for rank in other.ranks() {
            self.insert(rank);
        }
    }

    fn words(&self) -> &[u64] {
        match self {
            ErrorMask::Empty => &[],
            ErrorMask::Inline(bits) => std::slice::from_ref(bits),
            ErrorMask::Wide(words) => words,
        }
    }
}

/// The ranks a mask is indexed on: one per exception class of the program.
///
/// Built once per compilation by `hir_analyses::error_numbering`, in
/// most-derived-first order so a `switch` over the ranks tests the clause order
/// the source wrote.
#[derive(Debug, Clone, Default)]
pub struct ErrorRanks {
    /// Class → its rank.
    index: std::collections::HashMap<TypeId, u32>,
    /// Rank → its class, dense.
    order: Vec<TypeId>,
}

impl ErrorRanks {
    /// Number `classes` in the order given — the caller decides what that order
    /// means, and `error_numbering` gives it most-derived-first.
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

    /// The rank of `class`, when the program declares one.
    pub fn rank_of(&self, class: TypeId) -> Option<u32> {
        self.index.get(&class).copied()
    }

    /// The class at `rank`.
    pub fn class_at(&self, rank: u32) -> Option<TypeId> {
        self.order.get(rank as usize).copied()
    }

    /// How many classes are numbered.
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
        assert_eq!(mask.len(), 0);
        assert!(!mask.contains(3));
        mask.insert(3);
        assert!(!mask.is_empty());
        assert!(mask.contains(3));
        assert!(!mask.contains(4));
        assert_eq!(mask.ranks().collect::<Vec<_>>(), vec![3]);
    }

    /// Past 64 the mask widens instead of wrapping: a class that fits no word
    /// must still be reported, because a dropped one is an exception that
    /// reaches no handler.
    #[test]
    fn a_rank_past_the_first_word_widens_and_survives() {
        let mut mask = ErrorMask::of(0);
        mask.insert(64);
        mask.insert(200);
        assert!(mask.contains(0) && mask.contains(64) && mask.contains(200));
        assert!(!mask.contains(63) && !mask.contains(199));
        assert_eq!(mask.len(), 3);
        assert_eq!(mask.ranks().collect::<Vec<_>>(), vec![0, 64, 200]);
    }

    #[test]
    fn subset_and_union_answer_the_coverage_question() {
        let mut small = ErrorMask::of(1);
        let mut large = ErrorMask::of(1);
        large.insert(9);
        assert!(small.is_subset_of(&large));
        assert!(!large.is_subset_of(&small));
        small.union_assign(&large);
        assert!(large.is_subset_of(&small));
        assert_eq!(small.len(), 2);
    }

    #[test]
    fn ranks_are_dense_and_stable_per_class() {
        let mut ranks = ErrorRanks::default();
        let a = ranks.intern(TypeId::new(7));
        let b = ranks.intern(TypeId::new(9));
        assert_eq!((a, b), (0, 1));
        assert_eq!(ranks.intern(TypeId::new(7)), 0);
        assert_eq!(ranks.class_at(1), Some(TypeId::new(9)));
        assert_eq!(ranks.len(), 2);
    }
}

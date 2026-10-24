//! The "deepest data-carrying cache" comparison every cache probe makes.
//!
//! `cpuid`, sysfs and the Windows processor report each enumerate caches and
//! keep the last-level one; the ordering lives here so they cannot disagree.
//!
//! Entry: candidates arrive in any order. Exit: [`LargestCache::bytes`] is the
//! size of the highest level seen, the larger size winning inside one level.

/// The running answer of one enumeration.
#[derive(Default)]
pub(super) struct LargestCache {
    best: Option<Candidate>,
}

/// One cache an enumeration reported.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Candidate {
    /// Compared first: the last level is the one the prefetch guard is about,
    /// and a part whose L3 is smaller than the sum of its L2 slices would
    /// otherwise report the wrong one.
    level: u32,
    bytes: i64,
}

impl LargestCache {
    /// Offer a data-carrying cache of `level` holding `bytes`.
    pub(super) fn consider(&mut self, level: u32, bytes: i64) {
        let candidate = Candidate { level, bytes };
        if self.best.as_ref().is_none_or(|best| candidate > *best) {
            self.best = Some(candidate);
        }
    }

    /// Size of the deepest cache offered, or `None` when none was.
    pub(super) fn bytes(&self) -> Option<i64> {
        self.best.as_ref().map(|best| best.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_consider_prefers_the_deeper_level_over_the_larger_size() {
        let mut largest = LargestCache::default();
        largest.consider(2, 4 << 20);
        largest.consider(3, 1 << 20);
        assert_eq!(largest.bytes(), Some(1 << 20));
    }

    #[test]
    fn test_consider_prefers_the_larger_size_inside_one_level() {
        let mut largest = LargestCache::default();
        largest.consider(3, 1 << 20);
        largest.consider(3, 2 << 20);
        largest.consider(3, 1 << 10);
        assert_eq!(largest.bytes(), Some(2 << 20));
    }

    #[test]
    fn test_bytes_is_none_before_any_cache_is_offered() {
        assert_eq!(LargestCache::default().bytes(), None);
    }
}

//! First-claimant table — the mechanism behind "one key, one holder".
//!
//! A [`ClaimTable`] files the first claimant of each key and answers every
//! later claim with who already holds it.
//!
//! A producer that must refuse a second answer to the same question — two
//! traits supplying one method on one type, one method answered twice in one
//! block, one type equipped by two blocks — asks the table instead of
//! rescanning its rows, so the "who was first" rule is written once and cannot
//! drift between the sites that need it.
//!
//! Keys need only `PartialEq`: the callers' keys include types that cannot
//! hash.
//!
//! The table is a vector scanned in first-claim order, which also makes
//! iteration deterministic; it is meant for the small per-declaration tables a
//! checker builds, not for a program-wide index.
//!
//! It names no Axle type: key and claimant are the caller's own (R-09).

/// What a [`ClaimTable::claim`] found.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome<C> {
    /// Nobody held the key: the claimant is now its holder.
    Granted,
    /// The holder is the claimant itself — the same answer given twice.
    Reaffirmed,
    /// Another claimant already holds the key, and keeps it.
    Contested {
        /// The claimant that was first.
        holder: C,
    },
}

impl<C> ClaimOutcome<C> {
    /// `true` when the claim was the first for its key.
    pub fn is_granted(&self) -> bool {
        matches!(self, Self::Granted)
    }
}

/// The first claimant of each key, in first-claim order.
#[derive(Debug, Clone)]
pub struct ClaimTable<K, C> {
    holders: Vec<(K, C)>,
}

impl<K, C> Default for ClaimTable<K, C> {
    fn default() -> Self {
        Self {
            holders: Vec::new(),
        }
    }
}

impl<K: PartialEq, C: PartialEq + Clone> ClaimTable<K, C> {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// File `claimant` against `key`. The first claim wins and is never
    /// displaced: a later one learns who holds the key, it does not take it.
    pub fn claim(&mut self, key: K, claimant: C) -> ClaimOutcome<C> {
        match self.holders.iter().find(|(held, _)| *held == key) {
            None => {
                self.holders.push((key, claimant));
                ClaimOutcome::Granted
            }
            Some((_, holder)) if *holder == claimant => ClaimOutcome::Reaffirmed,
            Some((_, holder)) => ClaimOutcome::Contested {
                holder: holder.clone(),
            },
        }
    }

    /// The holder of `key`, if one has claimed it.
    pub fn holder(&self, key: &K) -> Option<&C> {
        self.holders
            .iter()
            .find(|(held, _)| held == key)
            .map(|(_, holder)| holder)
    }

    /// Every `(key, holder)` pair, in the order the keys were first claimed.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &C)> {
        self.holders.iter().map(|(key, holder)| (key, holder))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: u32 = 1;
    const SECOND: u32 = 2;
    const UNHASHABLE_KEY: f64 = 0.5;

    #[test]
    fn test_claim_first_claimant_is_granted_and_recorded() {
        let mut table: ClaimTable<&str, u32> = ClaimTable::new();
        assert_eq!(table.claim("run", FIRST), ClaimOutcome::Granted);
        assert_eq!(table.holder(&"run"), Some(&FIRST));
    }

    #[test]
    fn test_claim_other_claimant_is_contested_and_does_not_displace() {
        let mut table: ClaimTable<&str, u32> = ClaimTable::new();
        assert!(table.claim("run", FIRST).is_granted());
        assert_eq!(
            table.claim("run", SECOND),
            ClaimOutcome::Contested { holder: FIRST }
        );
        assert_eq!(table.holder(&"run"), Some(&FIRST));
    }

    #[test]
    fn test_claim_same_claimant_twice_is_reaffirmed_not_contested() {
        let mut table: ClaimTable<&str, u32> = ClaimTable::new();
        assert!(table.claim("run", FIRST).is_granted());
        assert_eq!(table.claim("run", FIRST), ClaimOutcome::Reaffirmed);
    }

    #[test]
    fn test_claim_distinct_keys_are_independent() {
        let mut table: ClaimTable<&str, u32> = ClaimTable::new();
        assert!(table.claim("a", FIRST).is_granted());
        assert!(table.claim("b", SECOND).is_granted());
    }

    #[test]
    fn test_claim_keys_without_hash_are_supported() {
        let mut table: ClaimTable<f64, u32> = ClaimTable::new();
        assert!(table.claim(UNHASHABLE_KEY, FIRST).is_granted());
        assert!(!table.claim(UNHASHABLE_KEY, SECOND).is_granted());
    }

    #[test]
    fn test_iter_follows_first_claim_order() {
        let mut table: ClaimTable<&str, u32> = ClaimTable::new();
        assert!(table.claim("b", FIRST).is_granted());
        assert!(table.claim("a", SECOND).is_granted());
        assert!(!table.claim("b", SECOND).is_granted());
        assert_eq!(
            table.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            vec!["b", "a"]
        );
    }

    #[test]
    fn test_later_contests_keep_naming_the_first_holder() {
        const THIRD: u32 = 3;
        let mut table: ClaimTable<&str, u32> = ClaimTable::new();
        assert!(table.claim("run", FIRST).is_granted());
        assert!(!table.claim("run", SECOND).is_granted());
        assert_eq!(
            table.claim("run", THIRD),
            ClaimOutcome::Contested { holder: FIRST }
        );
        assert_eq!(table.holder(&"run"), Some(&FIRST));
    }

    #[test]
    fn test_a_contest_on_one_key_leaves_every_other_key_open() {
        let mut table: ClaimTable<&str, u32> = ClaimTable::new();
        assert!(table.claim("a", FIRST).is_granted());
        assert!(!table.claim("a", SECOND).is_granted());
        assert!(
            table.claim("b", SECOND).is_granted(),
            "a different key is still unclaimed"
        );
    }

    #[test]
    fn test_iter_lists_each_key_once_under_its_first_holder() {
        let mut table: ClaimTable<&str, u32> = ClaimTable::new();
        assert!(table.claim("a", FIRST).is_granted());
        assert!(!table.claim("a", SECOND).is_granted());
        assert!(table.claim("b", SECOND).is_granted());
        let pairs: Vec<(&str, u32)> = table.iter().map(|(k, c)| (*k, *c)).collect();
        assert_eq!(pairs, vec![("a", FIRST), ("b", SECOND)]);
    }

    #[test]
    fn test_contest_on_an_unhashable_key_names_the_first_holder() {
        let mut table: ClaimTable<f64, u32> = ClaimTable::new();
        assert!(table.claim(UNHASHABLE_KEY, FIRST).is_granted());
        assert_eq!(
            table.claim(UNHASHABLE_KEY, SECOND),
            ClaimOutcome::Contested { holder: FIRST }
        );
    }

    #[test]
    fn test_is_granted_is_true_only_for_the_first_claim() {
        let mut table: ClaimTable<&str, u32> = ClaimTable::new();
        let first = table.claim("run", FIRST);
        let again = table.claim("run", FIRST);
        let other = table.claim("run", SECOND);
        assert!(first.is_granted());
        assert!(!again.is_granted(), "a reaffirmation is not a grant");
        assert!(!other.is_granted(), "a contest is not a grant");
    }
}

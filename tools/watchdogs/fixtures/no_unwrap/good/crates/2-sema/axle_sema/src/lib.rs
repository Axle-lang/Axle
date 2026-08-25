//! Every legitimate neighbour of `.unwrap()`, and one inside a test module.

use std::collections::HashMap;

/// `.unwrap_or*` is a total function and is not the forbidden call.
pub fn defaulted(map: &HashMap<u32, u32>) -> u32 {
    // No entry means the caller asked about a node nothing was filed for, and
    // zero is the identity this sum folds with — the direction that under-
    // reports rather than inventing a bound.
    map.get(&0).copied().unwrap_or_default()
}

/// `.expect` whose message states the invariant (CONV-022).
pub fn asserted(map: &HashMap<u32, u32>) -> u32 {
    *map.get(&0)
        .expect("the seed node is filed before any lookup runs")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a test a panic IS the assertion (CONV-033).
    #[test]
    fn test_defaulted_missing_key_is_zero() {
        let map: HashMap<u32, u32> = HashMap::new();
        assert_eq!(defaulted(&map), 0);
        assert_eq!(map.get(&1).copied().unwrap_or(7), 7);
        let filled: HashMap<u32, u32> = [(0, 3)].into_iter().collect();
        assert_eq!(*filled.get(&0).unwrap(), 3);
    }
}

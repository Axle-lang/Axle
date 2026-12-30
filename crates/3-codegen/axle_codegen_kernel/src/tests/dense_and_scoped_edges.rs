//! Edges of the dense id-keyed map and of the scoped cache set that flushes it.
//!
//! Each assertion reads an observable the flush or the removal must leave:
//! a neighbour still readable, an emptied map reading empty by both counters,
//! and a cache the set did not flush keeping its value.

use std::collections::HashMap;

use crate::caches::{BlockScoped, DenseMap, FnScoped, ScopedCacheSet};

/// Removing an unset slot between two occupants must leave both readable. A
/// removal that clears or shifts a neighbouring slot would silently drop a
/// value the caller still depends on.
#[test]
fn test_dense_map_remove_of_a_hole_leaves_its_neighbours_readable() {
    let mut map: DenseMap<u32, u64> = DenseMap::default();
    map.insert(1, 10);
    map.insert(3, 30);

    assert_eq!(map.remove(&2), None, "a hole has nothing to remove");
    assert_eq!(map.len(), 2, "the failed removal must not drop an occupant");
    assert_eq!(map.get(&1), Some(&10));
    assert_eq!(map.get(&3), Some(&30));
}

/// Removing the only occupant leaves a map that reads empty by its count and by
/// its emptiness test. The two must agree, or a flush decided by one of them
/// misses a cache the other calls live.
#[test]
fn test_dense_map_removing_its_only_entry_reads_empty_by_len_and_by_is_empty() {
    let mut map: DenseMap<u32, u64> = DenseMap::default();
    map.insert(4, 40);

    assert_eq!(map.remove(&4), Some(40));
    assert_eq!(map.len(), 0, "a removed slot is not counted");
    assert!(map.is_empty(), "an emptied map answers empty");
}

/// A block boundary with no block-scoped cache registered leaves every
/// function-scoped entry where it was. A rotation that flushed by the wrong
/// scope would throw away the dominator-stable values it exists to keep.
#[test]
fn test_rotate_keeps_all_function_scoped_entries_when_none_is_block_scoped() {
    let mut dominating: FnScoped<HashMap<u32, u64>> = FnScoped::default();
    dominating.insert(1, 10);
    dominating.insert(2, 20);
    {
        let mut set = ScopedCacheSet::new();
        set.add(&mut dominating);
        set.rotate_for_new_block();
        assert_eq!(
            set.live_entries(),
            2,
            "a block change must not flush a function-scoped cache"
        );
    }
    assert_eq!(
        dominating.len(),
        2,
        "both function-scoped entries are still held"
    );
}

/// A block boundary empties a block-scoped `Option` cache back to `None`, and
/// leaves the function-scoped `Option` beside it holding its value. The `Option`
/// clear is the one that writes the empty state rather than doing nothing.
#[test]
fn test_rotate_empties_a_block_scoped_option_and_keeps_a_function_scoped_one() {
    let mut block: BlockScoped<Option<u32>> = BlockScoped::default();
    let mut function: FnScoped<Option<u32>> = FnScoped::default();
    *block = Some(1);
    *function = Some(2);
    {
        let mut set = ScopedCacheSet::new();
        set.add(&mut block).add(&mut function);
        set.rotate_for_new_block();
    }

    assert_eq!(
        *block, None,
        "the block-scoped slot must be emptied to None"
    );
    assert_eq!(
        *function,
        Some(2),
        "the function-scoped slot must keep its value"
    );
}

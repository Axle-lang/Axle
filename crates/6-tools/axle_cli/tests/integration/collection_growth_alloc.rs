//! `--alloc-stats` on when a hash table grows: a new key past the load factor
//! rehashes, an overwrite at the same size does not.
//!
//! A rehash changes no answer, so only the allocation count shows one. Each case
//! is the same table filled to the threshold, then one more store.

use axle_common::abi::alloc_report::{ALLOCS, FREES};

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, field, AllocCounter};

/// Keys that bring a fresh 16-slot table to its 7/8 load factor.
const KEYS_AT_THE_THRESHOLD: u32 = 14;

/// The blocks a program built around `last_store` allocates, once it is known to
/// have run to its end and to have released them.
fn allocations(declaration: &str, store: &str, last_store: &str, tag: &str) -> u64 {
    let source = format!(
        "use std::collections::HashMap;
use std::collections::HashSet;
fn main() : i32 {{
    {declaration}
    for (i of 0..{KEYS_AT_THE_THRESHOLD}) {{ {store} }}
    {last_store}
    return t.size() as i32;
}}
"
    );
    let (code, report) = build_source_and_run_at(&source, AllocCounter::Counted, tag, OptLevel::O0);
    let size = code.unwrap_or_else(|| panic!("{tag} did not run:\n{report}"));
    assert!(
        size == KEYS_AT_THE_THRESHOLD as i32 || size == KEYS_AT_THE_THRESHOLD as i32 + 1,
        "{tag} holds {size} keys"
    );
    assert_eq!(field(&report, ALLOCS), field(&report, FREES), "{tag}");
    field(&report, ALLOCS)
}

/// A map past its load factor allocates for a new key and not for an overwrite.
#[test]
fn test_hashmap_put_of_a_key_already_there_does_not_rehash() {
    let count = |last: &str, tag: &str| {
        allocations(
            "let t = new HashMap<i64, i64>();",
            "t.put(i, i);",
            last,
            tag,
        )
    };
    let filled = count("", "map_filled");
    assert_eq!(count("t.put(3, 9);", "map_overwrite"), filled);
    assert!(count("t.put(99, 9);", "map_growth") > filled);
}

/// The set holds the same rule.
#[test]
fn test_hashset_add_of_an_element_already_there_does_not_rehash() {
    let count =
        |last: &str, tag: &str| allocations("let t = new HashSet<i64>();", "t.add(i);", last, tag);
    let filled = count("", "set_filled");
    assert_eq!(count("t.add(3);", "set_duplicate"), filled);
    assert!(count("t.add(99);", "set_growth") > filled);
}

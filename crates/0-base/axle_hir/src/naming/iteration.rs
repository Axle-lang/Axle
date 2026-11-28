//! The names `for (x of it)` iterates by.
//!
//! # Pipeline role
//!
//! Sema's `for-of` lowering recognises a type as iterable by the methods it
//! declares and writes the loop as calls to them, so these are a contract with
//! the stdlib's `collections.axle` declaration rather than strings a library
//! chose. A rename on one side only goes quiet: the recogniser stops matching
//! and the loop is refused as not iterable. The pairing is held against the
//! declaration by `test_reserved_iteration_contract_is_declared_as_written` in
//! `axle_stdlib/tests/ffi_symbols.rs`.
//!
//! # Entry / exit invariants
//!
//! Re-exported from the parent by name; nothing names this module directly.

/// The trait a class lists to be walked by `hasNext()` / `next()`. Read only
/// by the declaration test: recognition goes by the methods, so the name is a
/// guard that the stdlib still declares the trait the docs point at.
pub const ITERATOR_TRAIT_NAME: &str = "Iterator";

/// The guard of the iterator protocol: `true` while an element remains.
pub const HAS_NEXT_METHOD: &str = "hasNext";

/// The step of the iterator protocol: the next element.
pub const NEXT_METHOD: &str = "next";

/// The trait a class lists to be walked by slot cursor; a name guard, like
/// [`ITERATOR_TRAIT_NAME`].
pub const ITERABLE_TRAIT_NAME: &str = "Iterable";

/// The cursor protocol's search: the first live slot at or after `from`, or a
/// negative number when none remains.
pub const NEXT_SLOT_METHOD: &str = "nextSlot";

/// The cursor protocol's read: the element a slot `nextSlot` returned holds.
pub const ELEMENT_AT_METHOD: &str = "elementAt";

/// What a compiler-written local that the loop's own AST must *name* starts
/// with.
///
/// Not the `__` prefix the HIR-built temporaries use: those never go through an
/// identifier lookup, and a `__` name read from AST is refused in user code as
/// reserved for the standard library. `$` cannot appear in a source identifier,
/// so a name carrying it can neither be written by the author nor collide with
/// anything they wrote, and `is_internal` recognises it.
pub const SYNTHETIC_LOCAL_PREFIX: &str = "$";

/// The binding that holds a computed array for the length of its counted loop.
pub const FOR_ARRAY_LOCAL: &str = "$for_array";

/// The induction variable of the counted loop an array `for-of` becomes.
pub const FOR_INDEX_LOCAL: &str = "$for_index";

/// The binding that holds the end of a range loop, evaluated once at entry.
pub const FOR_RANGE_END_LOCAL: &str = "$for_range_end";

/// The binding that holds the start of a range loop when it is evaluated ahead
/// of a hoisted end, so the two keep their written order.
pub const FOR_RANGE_START_LOCAL: &str = "$for_range_start";

/// The binding that holds a computed iterable for the length of its loop.
pub const FOR_ITERATOR_LOCAL: &str = "$for_iterator";

/// The binding that holds a computed range value for the length of the counted
/// loop its `start` / `end` / `inclusive` fields become.
pub const FOR_RANGE_VALUE_LOCAL: &str = "$for_range_value";

/// The cursor a slot-walking loop resumes its search from.
pub const FOR_CURSOR_LOCAL: &str = "$for_cursor";

/// The slot the current iteration of a slot-walking loop reads.
pub const FOR_SLOT_LOCAL: &str = "$for_slot";

#[cfg(test)]
mod tests {
    use crate::naming::is_internal;

    use super::*;

    /// Every loop-written local carries the synthetic prefix, so it cannot be
    /// spelled in source and `is_internal` keeps it off anything that reports
    /// on the author's bindings.
    #[test]
    fn test_loop_locals_carry_the_synthetic_prefix() {
        for name in [
            FOR_ARRAY_LOCAL,
            FOR_INDEX_LOCAL,
            FOR_RANGE_END_LOCAL,
            FOR_RANGE_START_LOCAL,
            FOR_ITERATOR_LOCAL,
            FOR_RANGE_VALUE_LOCAL,
            FOR_CURSOR_LOCAL,
            FOR_SLOT_LOCAL,
        ] {
            assert!(name.starts_with(SYNTHETIC_LOCAL_PREFIX), "{name}");
            assert!(is_internal(name), "{name}");
        }
    }

    /// The prefix is not one a source identifier can start with, which is what
    /// keeps the names from colliding with anything an author wrote.
    #[test]
    fn test_synthetic_prefix_is_not_an_identifier_start() {
        assert!(!SYNTHETIC_LOCAL_PREFIX.starts_with(|c: char| c.is_alphabetic() || c == '_'));
    }
}

//! A kernel reading the word intrinsics Axle offers — the surface table of
//! `axle_common::word_access` — where only the width and byte order of a word
//! (`axle_common::word`) are mechanism it may read.

use axle_common::word_access::WORD_INTRINSICS;

/// How many word intrinsics the language names.
pub fn count() -> usize {
    WORD_INTRINSICS.len()
}

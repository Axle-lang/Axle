//! `HashSet<T>` — `Mutex<HashSet<S>>` per hashable mono dim plus a
//! `Mutex<Vec<f64>>` linear-scan fallback for f64.
//!
//! Hashable T (i32 / i64 / string) → real `HashSet<S>`. f64 →
//! `Vec<f64>` with linear scan; documented limitation, keeps the
//! FFI surface uniform across all four mono dimensions.

#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(non_camel_case_types)]

use std::collections::HashSet;

use crate::native::handles;
use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;
use paste::paste;

macro_rules! impl_hashset_hashable {
    ($dim:ident, $T:ty, $S:ty, $to_store:expr) => {
        paste! {
            // `ahash::RandomState` — see the note in `hashmap.rs`:
            // ~5x faster than SipHash on small keys, random-seeded
            // so HashDoS resistance is kept. `HSetInner` is the bare
            // set; `HSet` is the boxed `Mutex<_>`. Access via
            // `handles::with_locked`, which elides the lock while the
            // process is single-threaded.
            type [<HSetInner_ $dim>] = HashSet<$S, ahash::RandomState>;
            type [<HSet_ $dim>] = Mutex<[<HSetInner_ $dim>]>;

            #[axle_native]
            fn [<__axle_stdlib_collections_HashSet_ $dim _new>]() -> i64 {
                handles::register::<[<HSet_ $dim>]>(Mutex::new(HashSet::default()))
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashSet_ $dim _add>](handle: i64, v: $T) -> bool {
                let stored: $S = ($to_store)(v);
                handles::with_locked::<[<HSetInner_ $dim>], bool>(handle, false, |s| s.insert(stored))
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashSet_ $dim _remove>](handle: i64, v: $T) -> bool {
                let needle: $S = ($to_store)(v);
                handles::with_locked::<[<HSetInner_ $dim>], bool>(handle, false, |s| s.remove(&needle))
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashSet_ $dim _contains>](handle: i64, v: $T) -> bool {
                let needle: $S = ($to_store)(v);
                handles::with_locked::<[<HSetInner_ $dim>], bool>(handle, false, |s| {
                    s.contains(&needle)
                })
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashSet_ $dim _size>](handle: i64) -> i32 {
                handles::with_locked::<[<HSetInner_ $dim>], i32>(handle, 0, |s| s.len() as i32)
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashSet_ $dim _isEmpty>](handle: i64) -> bool {
                handles::with_locked::<[<HSetInner_ $dim>], bool>(handle, true, |s| s.is_empty())
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashSet_ $dim _clear>](handle: i64) {
                handles::with_locked::<[<HSetInner_ $dim>], ()>(handle, (), |s| s.clear());
            }
        }
    };
}

impl_hashset_hashable!(i32, i32, i32, |v: i32| v);
impl_hashset_hashable!(i64, i64, i64, |v: i64| v);
impl_hashset_hashable!(string, AxleString, String, |v: AxleString| v
    .as_str()
    .to_string());

// f64 set — Vec-backed linear scan. NaN is an outlier here: `==` says
// NaN != NaN, so `contains(NaN)` returns false and `add(NaN)` never
// dedups against a prior NaN. That matches Rust's stdlib for f64
// equality, just slower than the hashable variants.
type HSetInner_f64 = Vec<f64>;
type HSet_f64 = Mutex<HSetInner_f64>;

#[axle_native]
fn __axle_stdlib_collections_HashSet_f64_new() -> i64 {
    handles::register::<HSet_f64>(Mutex::new(Vec::new()))
}

#[axle_native]
fn __axle_stdlib_collections_HashSet_f64_add(handle: i64, v: f64) -> bool {
    handles::with_locked::<HSetInner_f64, bool>(handle, false, |g| {
        if g.contains(&v) {
            false
        } else {
            g.push(v);
            true
        }
    })
}

#[axle_native]
fn __axle_stdlib_collections_HashSet_f64_remove(handle: i64, v: f64) -> bool {
    handles::with_locked::<HSetInner_f64, bool>(handle, false, |g| {
        if let Some(i) = g.iter().position(|x| *x == v) {
            g.swap_remove(i);
            true
        } else {
            false
        }
    })
}

#[axle_native]
fn __axle_stdlib_collections_HashSet_f64_contains(handle: i64, v: f64) -> bool {
    handles::with_locked::<HSetInner_f64, bool>(handle, false, |g| g.contains(&v))
}

#[axle_native]
fn __axle_stdlib_collections_HashSet_f64_size(handle: i64) -> i32 {
    handles::with_locked::<HSetInner_f64, i32>(handle, 0, |g| g.len() as i32)
}

#[axle_native]
fn __axle_stdlib_collections_HashSet_f64_isEmpty(handle: i64) -> bool {
    handles::with_locked::<HSetInner_f64, bool>(handle, true, |g| g.is_empty())
}

#[axle_native]
fn __axle_stdlib_collections_HashSet_f64_clear(handle: i64) {
    handles::with_locked::<HSetInner_f64, ()>(handle, (), |g| g.clear());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashset_i64_dedupes() {
        let h = __axle_stdlib_collections_HashSet_i64_new();
        assert!(__axle_stdlib_collections_HashSet_i64_add(h, 7));
        assert!(!__axle_stdlib_collections_HashSet_i64_add(h, 7));
        assert!(__axle_stdlib_collections_HashSet_i64_contains(h, 7));
        assert_eq!(__axle_stdlib_collections_HashSet_i64_size(h), 1);
        handles::release::<HSet_i64>(h);
    }

    #[test]
    fn hashset_f64_linear_scan() {
        let h = __axle_stdlib_collections_HashSet_f64_new();
        assert!(__axle_stdlib_collections_HashSet_f64_add(h, 1.5));
        assert!(!__axle_stdlib_collections_HashSet_f64_add(h, 1.5));
        assert!(__axle_stdlib_collections_HashSet_f64_contains(h, 1.5));
        assert!(!__axle_stdlib_collections_HashSet_f64_contains(h, 2.5));
        assert!(__axle_stdlib_collections_HashSet_f64_remove(h, 1.5));
        assert_eq!(__axle_stdlib_collections_HashSet_f64_size(h), 0);
        handles::release::<HSet_f64>(h);
    }
}

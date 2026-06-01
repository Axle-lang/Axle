//! `ArrayList<T>` — `Mutex<Vec<S>>` per mono dim, fanned out by
//! `impl_arraylist_for!` for `T ∈ {i32, i64, f64, string}`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(non_camel_case_types)]

use crate::native::handles;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;
use paste::paste;

macro_rules! impl_arraylist_for {
    (
        $dim:ident,         // mono-dim ident (i32 / i64 / f64 / string)
        $T:ty,              // FFI surface type
        $S:ty,              // storage type (must impl PartialEq)
        $to_store:expr,     // FnOnce($T) -> $S
        $to_ffi:expr,       // Fn(&$S) -> $T   (clones when needed)
        $default:expr       // $T placeholder for post-throw return
    ) => {
        paste! {
            // `AListInner` is the bare `Vec`; `AList` is what's
            // boxed (`Mutex<_>`). Access goes through
            // `handles::with_mut` / `with_locked`, which elide the
            // `Mutex` lock while the process is single-threaded.
            type [<AListInner_ $dim>] = Vec<$S>;
            type [<AList_ $dim>] = Mutex<[<AListInner_ $dim>]>;

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _new>]() -> i64 {
                handles::register::<[<AList_ $dim>]>(Mutex::new(Vec::new()))
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _add>](handle: i64, v: $T) {
                let stored: $S = ($to_store)(v);
                handles::with_locked::<[<AListInner_ $dim>], ()>(handle, (), |l| l.push(stored));
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _get>](
                handle: i64, index: i32, _err: *mut AxleException,
            ) -> $T {
                let opt = handles::with_mut::<[<AListInner_ $dim>], Option<$S>>(handle, |g| {
                    if index < 0 || (index as usize) >= g.len() {
                        None
                    } else {
                        Some(g[index as usize].clone())
                    }
                });
                match opt.flatten() {
                    Some(s) => ($to_ffi)(&s),
                    None => {
                        AxleException::index_out_of_bounds(&format!(
                            "ArrayList<{}>.get({}): out of bounds", stringify!($dim), index
                        ));
                        $default
                    }
                }
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _set>](
                handle: i64, index: i32, v: $T, _err: *mut AxleException,
            ) -> $T {
                let new_stored: $S = ($to_store)(v);
                let opt = handles::with_mut::<[<AListInner_ $dim>], Option<$S>>(handle, |g| {
                    if index < 0 || (index as usize) >= g.len() {
                        None
                    } else {
                        let old = g[index as usize].clone();
                        g[index as usize] = new_stored;
                        Some(old)
                    }
                });
                match opt.flatten() {
                    Some(s) => ($to_ffi)(&s),
                    None => {
                        AxleException::index_out_of_bounds(&format!(
                            "ArrayList<{}>.set({}): out of bounds", stringify!($dim), index
                        ));
                        $default
                    }
                }
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _removeAt>](
                handle: i64, index: i32, _err: *mut AxleException,
            ) -> $T {
                let opt = handles::with_mut::<[<AListInner_ $dim>], Option<$S>>(handle, |g| {
                    if index < 0 || (index as usize) >= g.len() {
                        None
                    } else {
                        Some(g.remove(index as usize))
                    }
                });
                match opt.flatten() {
                    Some(s) => ($to_ffi)(&s),
                    None => {
                        AxleException::index_out_of_bounds(&format!(
                            "ArrayList<{}>.removeAt({}): out of bounds", stringify!($dim), index
                        ));
                        $default
                    }
                }
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _indexOf>](handle: i64, v: $T) -> i32 {
                let needle: $S = ($to_store)(v);
                handles::with_locked::<[<AListInner_ $dim>], i32>(handle, -1, |l| {
                    l.iter().position(|x| *x == needle)
                        .map(|i| i as i32)
                        .unwrap_or(-1)
                })
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _contains>](handle: i64, v: $T) -> bool {
                let needle: $S = ($to_store)(v);
                handles::with_locked::<[<AListInner_ $dim>], bool>(handle, false, |l| {
                    l.contains(&needle)
                })
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _size>](handle: i64) -> i32 {
                handles::with_locked::<[<AListInner_ $dim>], i32>(handle, 0, |l| l.len() as i32)
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _isEmpty>](handle: i64) -> bool {
                handles::with_locked::<[<AListInner_ $dim>], bool>(handle, true, |l| l.is_empty())
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_ArrayList_ $dim _clear>](handle: i64) {
                handles::with_locked::<[<AListInner_ $dim>], ()>(handle, (), |l| l.clear());
            }
        }
    };
}

// f64's `PartialEq` says NaN != NaN, so `indexOf`/`contains` on a
// list containing NaN won't find it — acceptable for a stdlib that
// won't make NaN a first-class element.
impl_arraylist_for!(i32, i32, i32, |v: i32| v, |s: &i32| *s, 0_i32);
impl_arraylist_for!(i64, i64, i64, |v: i64| v, |s: &i64| *s, 0_i64);
impl_arraylist_for!(f64, f64, f64, |v: f64| v, |s: &f64| *s, 0.0_f64);
impl_arraylist_for!(
    string,
    AxleString,
    String,
    |v: AxleString| v.as_str().to_string(),
    |s: &String| AxleString::from_rust(s.clone()),
    AxleString::empty()
);

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::lang::exception_name as exception_class_name;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn arraylist_i32_add_get_round_trip() {
        let h = __axle_stdlib_collections_ArrayList_i32_new();
        let mut e = AxleException;
        __axle_stdlib_collections_ArrayList_i32_add(h, 1);
        __axle_stdlib_collections_ArrayList_i32_add(h, 2);
        __axle_stdlib_collections_ArrayList_i32_add(h, 3);
        assert_eq!(__axle_stdlib_collections_ArrayList_i32_size(h), 3);
        assert_eq!(__axle_stdlib_collections_ArrayList_i32_get(h, 0, &mut e), 1);
        assert_eq!(__axle_stdlib_collections_ArrayList_i32_get(h, 2, &mut e), 3);
        handles::release::<AList_i32>(h);
    }

    #[test]
    fn arraylist_string_round_trip() {
        let h = __axle_stdlib_collections_ArrayList_string_new();
        let mut e = AxleException;
        __axle_stdlib_collections_ArrayList_string_add(h, s("alpha"));
        __axle_stdlib_collections_ArrayList_string_add(h, s("beta"));
        let g = __axle_stdlib_collections_ArrayList_string_get(h, 1, &mut e);
        assert_eq!(g.as_str(), "beta");
        assert!(__axle_stdlib_collections_ArrayList_string_contains(
            h,
            s("alpha")
        ));
        assert_eq!(
            __axle_stdlib_collections_ArrayList_string_indexOf(h, s("beta")),
            1
        );
        handles::release::<AList_string>(h);
    }

    #[test]
    fn arraylist_get_oob_throws() {
        let h = __axle_stdlib_collections_ArrayList_i32_new();
        let mut e = AxleException;
        let _ = __axle_stdlib_collections_ArrayList_i32_get(h, 0, &mut e);
        assert_eq!(
            AxleException::last_raised().expect("expected throw").0,
            exception_class_name::INDEX_OUT_OF_BOUNDS,
        );
        handles::release::<AList_i32>(h);
    }
}

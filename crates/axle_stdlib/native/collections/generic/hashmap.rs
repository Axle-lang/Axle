//! `HashMap<K, V>` — `Mutex<HashMap<KS, VS>>` per mono dim pair.
//!
//! K ∈ {i32, i64, string} × V ∈ {i32, i64, f64, string} = 12 storage
//! types. K must be `Eq + Hash`, V only `Clone`. f64 keys are
//! intentionally not provided (NaN-equality + precision footguns).

#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(non_camel_case_types)]

use std::collections::HashMap;

use crate::native::handles;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;
use paste::paste;

macro_rules! impl_hashmap_for {
    (
        $kdim:ident, $vdim:ident,
        $K:ty, $KS:ty, $k_to_store:expr,
        $V:ty, $VS:ty, $v_to_store:expr, $v_to_ffi:expr, $v_default:expr
    ) => {
        paste! {
            // `ahash::RandomState` instead of the default SipHash
            // `RandomState`: ~5x faster on the small (i32/i64/string)
            // keys these collections hold, random-seeded so HashDoS
            // resistance is preserved.
            //
            // `HMapInner` is the bare map; `HMap` is what's actually
            // boxed (`Mutex<_>`). Access goes through
            // `handles::with_mut` / `with_locked`, which elide the
            // `Mutex` lock entirely while the process is
            // single-threaded — so the hot loop pays zero atomics.
            type [<HMapInner_ $kdim _ $vdim>] =
                HashMap<$KS, $VS, ahash::RandomState>;
            type [<HMap_ $kdim _ $vdim>] = Mutex<[<HMapInner_ $kdim _ $vdim>]>;

            #[axle_native]
            fn [<__axle_stdlib_collections_HashMap_ $kdim _ $vdim _new>]() -> i64 {
                handles::register::<[<HMap_ $kdim _ $vdim>]>(Mutex::new(HashMap::default()))
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashMap_ $kdim _ $vdim _put>](
                handle: i64, k: $K, v: $V,
            ) {
                let key: $KS = ($k_to_store)(k);
                let val: $VS = ($v_to_store)(v);
                handles::with_locked::<[<HMapInner_ $kdim _ $vdim>], ()>(handle, (), |m| {
                    m.insert(key, val);
                });
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashMap_ $kdim _ $vdim _get>](
                handle: i64, k: $K, _err: *mut AxleException,
            ) -> $V {
                let key: $KS = ($k_to_store)(k);
                let opt = handles::with_mut::<[<HMapInner_ $kdim _ $vdim>], Option<$VS>>(
                    handle,
                    |m| m.get(&key).cloned(),
                );
                match opt.flatten() {
                    Some(s) => ($v_to_ffi)(&s),
                    None => {
                        AxleException::no_such_element(&format!(
                            "HashMap<{}, {}>.get: missing key",
                            stringify!($kdim), stringify!($vdim),
                        ));
                        $v_default
                    }
                }
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashMap_ $kdim _ $vdim _remove>](
                handle: i64, k: $K,
            ) -> bool {
                let key: $KS = ($k_to_store)(k);
                handles::with_locked::<[<HMapInner_ $kdim _ $vdim>], bool>(
                    handle, false, |m| m.remove(&key).is_some(),
                )
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashMap_ $kdim _ $vdim _containsKey>](
                handle: i64, k: $K,
            ) -> bool {
                let key: $KS = ($k_to_store)(k);
                handles::with_locked::<[<HMapInner_ $kdim _ $vdim>], bool>(
                    handle, false, |m| m.contains_key(&key),
                )
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashMap_ $kdim _ $vdim _size>](handle: i64) -> i32 {
                handles::with_locked::<[<HMapInner_ $kdim _ $vdim>], i32>(
                    handle, 0, |m| m.len() as i32,
                )
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashMap_ $kdim _ $vdim _isEmpty>](handle: i64) -> bool {
                handles::with_locked::<[<HMapInner_ $kdim _ $vdim>], bool>(
                    handle, true, |m| m.is_empty(),
                )
            }

            #[axle_native]
            fn [<__axle_stdlib_collections_HashMap_ $kdim _ $vdim _clear>](handle: i64) {
                handles::with_locked::<[<HMapInner_ $kdim _ $vdim>], ()>(
                    handle, (), |m| m.clear(),
                );
            }
        }
    };
}

// Cartesian product K × V. Three K dims × four V dims = 12.
macro_rules! hashmap_for_v {
    ($kdim:ident, $K:ty, $KS:ty, $k_to_store:expr) => {
        impl_hashmap_for!(
            $kdim,
            i32,
            $K,
            $KS,
            $k_to_store,
            i32,
            i32,
            |v: i32| v,
            |s: &i32| *s,
            0_i32
        );
        impl_hashmap_for!(
            $kdim,
            i64,
            $K,
            $KS,
            $k_to_store,
            i64,
            i64,
            |v: i64| v,
            |s: &i64| *s,
            0_i64
        );
        impl_hashmap_for!(
            $kdim,
            f64,
            $K,
            $KS,
            $k_to_store,
            f64,
            f64,
            |v: f64| v,
            |s: &f64| *s,
            0.0_f64
        );
        impl_hashmap_for!(
            $kdim,
            string,
            $K,
            $KS,
            $k_to_store,
            AxleString,
            String,
            |v: AxleString| v.as_str().to_string(),
            |s: &String| AxleString::from_rust(s.clone()),
            AxleString::empty()
        );
    };
}

hashmap_for_v!(i32, i32, i32, |v: i32| v);
hashmap_for_v!(i64, i64, i64, |v: i64| v);
hashmap_for_v!(string, AxleString, String, |v: AxleString| v
    .as_str()
    .to_string());

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::stdlib_metadata::exception_class_name;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn hashmap_string_i64_round_trip() {
        let h = __axle_stdlib_collections_HashMap_string_i64_new();
        let mut e = AxleException;
        __axle_stdlib_collections_HashMap_string_i64_put(h, s("a"), 1);
        __axle_stdlib_collections_HashMap_string_i64_put(h, s("b"), 2);
        assert_eq!(
            __axle_stdlib_collections_HashMap_string_i64_get(h, s("a"), &mut e),
            1
        );
        assert!(__axle_stdlib_collections_HashMap_string_i64_containsKey(
            h,
            s("b")
        ));
        assert!(__axle_stdlib_collections_HashMap_string_i64_remove(
            h,
            s("a")
        ));
        assert!(!__axle_stdlib_collections_HashMap_string_i64_containsKey(
            h,
            s("a")
        ));
        handles::release::<HMap_string_i64>(h);
    }

    #[test]
    fn hashmap_missing_get_throws() {
        let h = __axle_stdlib_collections_HashMap_i32_i32_new();
        let mut e = AxleException;
        let _ = __axle_stdlib_collections_HashMap_i32_i32_get(h, 99, &mut e);
        assert_eq!(
            AxleException::last_raised().expect("expected throw").0,
            exception_class_name::NO_SUCH_ELEMENT,
        );
        handles::release::<HMap_i32_i32>(h);
    }
}

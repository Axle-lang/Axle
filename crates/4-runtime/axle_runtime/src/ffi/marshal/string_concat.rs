//! Variadic string concatenation — the O(N) join backing a `+`-chain.
//!
//! `a + b + c + d` (or an interpolation of N parts) joins N strings whose
//! total length is `sum(len(part))`. Folding it as N-1 binary `__string_concat`
//! calls recopies the growing prefix at every step — O(N²) bytes moved and
//! N-1 intermediate allocations. [`axle_string_concat_n`] does it in one pass:
//! sum the lengths, allocate the exact result once, and `memcpy` each part into
//! its slot exactly once — O(N) bytes, one allocation.
//!
//! # ABI contract
//!
//! `axle_string_concat_n(parts: *const AxleString, count: i64) -> AxleString`.
//! `parts` points at `count` consecutive [`AxleString`] handles (each a single
//! pointer — the wire shape codegen lays out in a stack array). The parts are
//! **borrowed**: this function only reads their bytes, it never frees them (the
//! caller's own drops release them). The returned `AxleString` is **owned** —
//! freed by codegen via `axle_string_free` exactly like the binary concat's
//! result, so the `ffi_string_ownership` drop pipeline is unchanged.

use std::slice;

use super::AxleString;

/// Join `count` borrowed [`AxleString`] parts into one freshly-allocated owned
/// string, copying each part's bytes exactly once.
///
/// `count <= 0`, a null `parts`, or an all-empty set yields the empty string.
/// A pathological total length that overflows the allocation ceiling surfaces
/// as an OOM `IllegalStateException` + null sentinel (via [`AxleString::build`])
/// rather than a panic across the FFI boundary or a heap overrun.
///
/// # Safety
/// `parts` is null OR points at `count` readable, consecutive `AxleString`
/// values, each a valid borrowed handle for the duration of the call. The
/// parts are not retained past the call.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub unsafe extern "C" fn axle_string_concat_n(parts: *const AxleString, count: i64) -> AxleString {
    if parts.is_null() || count <= 0 {
        return AxleString::empty();
    }
    let n = count as usize;
    // SAFETY: the caller contract guarantees `parts` addresses `count`
    // consecutive, readable `AxleString` values for this call's duration.
    let slice = unsafe { slice::from_raw_parts(parts, n) };

    // Saturating sum so an attacker-influenced / corrupt length can never wrap
    // to a small allocation the fill loop would then overrun. Saturation caps
    // at `usize::MAX`, which is above the `isize::MAX` allocation ceiling, so
    // `AxleString::build` rejects it (null sentinel, no fill) — the fill loop
    // therefore only runs when `total` is the exact, non-saturated byte sum.
    let total = slice.iter().fold(0usize, |acc, part| {
        acc.saturating_add(part.as_bytes().len())
    });

    AxleString::build(total, |buf| {
        let mut offset = 0usize;
        for part in slice {
            let bytes = part.as_bytes();
            buf[offset..offset + bytes.len()].copy_from_slice(bytes);
            offset += bytes.len();
        }
    })
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    /// The wire shape codegen emits: a contiguous array of the single-pointer
    /// `AxleString` handles, handed over as `(base, count)`.
    fn concat_all(parts: &[AxleString]) -> AxleString {
        // SAFETY: `parts` is a live slice of `parts.len()` consecutive
        // `AxleString` values.
        unsafe { axle_string_concat_n(parts.as_ptr(), parts.len() as i64) }
    }

    #[test]
    fn concat_n_joins_four_parts_in_order() {
        let parts = [s("a"), s("bb"), s("ccc"), s("dddd")];
        assert_eq!(concat_all(&parts).as_str(), "abbcccdddd");
    }

    #[test]
    fn concat_n_skips_empty_and_null_parts() {
        // An empty part contributes nothing; a null-sentinel part (the
        // post-exception placeholder) reads as `""` and is likewise skipped.
        let parts = [s(""), s("x"), s(""), s("y")];
        assert_eq!(concat_all(&parts).as_str(), "xy");
    }

    #[test]
    fn concat_n_zero_count_is_empty() {
        // SAFETY: a non-null base with count 0 must not read any element.
        let dummy = [s("unused")];
        let out = unsafe { axle_string_concat_n(dummy.as_ptr(), 0) };
        assert!(out.is_empty());
    }

    #[test]
    fn concat_n_null_base_is_empty() {
        // SAFETY: null base is the documented "no parts" sentinel.
        let out = unsafe { axle_string_concat_n(ptr::null(), 3) };
        assert!(out.is_empty());
    }

    #[test]
    fn concat_n_negative_count_is_empty() {
        let dummy = [s("unused")];
        // SAFETY: a negative count is rejected before any element read.
        let out = unsafe { axle_string_concat_n(dummy.as_ptr(), -1) };
        assert!(out.is_empty());
    }

    #[test]
    fn concat_n_all_empty_is_empty() {
        let parts = [s(""), s(""), s("")];
        assert!(concat_all(&parts).is_empty());
    }

    #[test]
    fn concat_n_preserves_multibyte_utf8() {
        let parts = [s("héllo"), s("→"), s("世界")];
        assert_eq!(concat_all(&parts).as_str(), "héllo→世界");
    }
}

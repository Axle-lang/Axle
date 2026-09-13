//! String duplication — the acquisition operation a container performs on a
//! `string` element it stores.
//!
//! A container acquires its own reference to every element it keeps and never
//! takes the caller's. A `Shared<U>` element is acquired with a refcount
//! increment; a `string` has no refcount, so it is acquired by copying its
//! bytes. That copy is this function, emitted by sema in front of the element
//! store (`stdlib_class::instantiate::element_ownership`), which is what lets
//! `m.put(k, v)` leave the caller's `k` valid and owned by the caller.
//!
//! # ABI contract
//!
//! `axle_string_clone(ptr: *const c_char) -> AxleString`. The source is
//! **borrowed** — spelled as a raw data pointer like every other reading leaf
//! (`string_len`, `byte_at`), read and never freed, so the caller's own drop
//! still releases it. The result is **owned**, released through
//! `axle_string_free` like every other owned buffer.
//!
//! A cloned literal comes back as a heap buffer with a real length header:
//! `STATIC_LEN_TAG` is not carried over, because the copy *is* on the heap.
//! That is what keeps a container's per-slot teardown uniform — it frees every
//! element it holds without asking where the element came from.
//!
//! Unlike `string_len` / `string_free` this is an ordinary submodule, not one
//! of the standalone-compiled inlinable leaves: it allocates, so the call to
//! the allocator dominates and there is nothing for a fold to save.

use std::os::raw::c_char;
use std::slice;

use super::{axle_string_byte_len, AxleString};

/// Copy the payload behind `ptr` into a freshly-allocated owned string.
///
/// A null source or an empty payload yields the empty string — itself a real
/// heap allocation, so the result is releasable either way and the caller
/// never has to branch on it. A corrupt / pathological length surfaces as an
/// OOM `IllegalStateException` + null sentinel through [`AxleString::build`],
/// never as a panic across the FFI boundary.
///
/// # Safety
/// `ptr` is null OR a data pointer from `alloc_string` (the only string
/// allocator), so its `i64` length header is valid and the payload is readable
/// for that many bytes. The source is not retained past the call.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_string_clone(ptr: *const c_char) -> AxleString {
    // The leaf masks the static-literal tag off the header, so a literal
    // source clones its real payload rather than ~2^63 bytes.
    let len = axle_string_byte_len(ptr) as usize;
    if ptr.is_null() || len == 0 {
        return AxleString::empty();
    }
    // SAFETY: `ptr` is a live `alloc_string` payload and `len` is its own
    // header's length, clamped to `isize::MAX` by the leaf — so the slice is
    // within one allocation and within the intrinsic bound.
    let bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len) };
    AxleString::build(len, |buf| buf.copy_from_slice(bytes))
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    /// The raw data pointer, which is what codegen passes.
    fn raw(s: &AxleString) -> *const c_char {
        s.as_str().as_ptr() as *const c_char
    }

    #[test]
    fn clone_reproduces_the_payload() {
        let src = s("hello");
        assert_eq!(axle_string_clone(raw(&src)).as_str(), "hello");
    }

    #[test]
    fn clone_is_a_distinct_allocation() {
        // The whole point of the acquisition rule: the container must not end
        // up holding the caller's pointer. Same bytes, different address.
        let src = s("shared");
        let dup = axle_string_clone(raw(&src));
        assert_eq!(dup.as_str(), src.as_str());
        assert_ne!(
            src.as_str().as_ptr(),
            dup.as_str().as_ptr(),
            "a clone that aliases its source would re-open the double-free \
             the acquisition rule exists to close"
        );
    }

    #[test]
    fn clone_preserves_multibyte_utf8() {
        let src = s("héllo→世界");
        assert_eq!(axle_string_clone(raw(&src)).as_str(), "héllo→世界");
    }

    #[test]
    fn clone_of_empty_is_empty() {
        let src = s("");
        assert!(axle_string_clone(raw(&src)).is_empty());
    }

    /// Error case (CONV-033): null is the post-exception sentinel every shim
    /// with an `AxleString` return may hand on, so it must clone to the empty
    /// string rather than dereference.
    #[test]
    fn clone_of_null_source_is_empty() {
        assert!(axle_string_clone(ptr::null()).is_empty());
    }
}

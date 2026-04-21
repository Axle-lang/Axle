//! FFI marshalling types: the Axle-side representation of `string`
//! and `throws`.
//!
//! Audit `AXLE_STDLIB_REFONTE.md` §8.3–§8.4. Every `native fn` that
//! takes or returns a `string`, or that `throws` an exception,
//! goes through these two `#[repr(C)]` structs so the LLVM ABI
//! matches exactly on both sides.
//!
//! Ownership contract (audit §8.3, annex C):
//! - An `AxleString` passed as a parameter is **borrowed** — the
//!   Axle runtime retains ownership and will drop it.
//! - An `AxleString` returned by value is **transferred** — the
//!   runtime becomes responsible for freeing it via
//!   `__axle_runtime_string_drop`.
//! - `AxleString::from_rust` leaks a `Box<[u8]>` — don't call
//!   outside an FFI return position.

use std::slice;

/// C-compatible view on a UTF-8 string owned by either the Axle
/// runtime or a leaked Rust `Box<[u8]>`.
#[repr(C)]
pub struct AxleString {
    /// Pointer to UTF-8 bytes. May be null only if `len == 0`.
    pub data: *const u8,
    /// Byte length (not codepoint count).
    pub len: i64,
}

impl AxleString {
    /// Build an `AxleString` that owns `s`'s bytes by leaking them
    /// into a raw pointer. The Axle runtime takes ownership at the
    /// call boundary and is responsible for freeing via
    /// `__axle_runtime_string_drop`.
    pub fn from_rust(s: String) -> Self {
        let boxed: Box<[u8]> = s.into_bytes().into_boxed_slice();
        let len = boxed.len() as i64;
        // SAFETY: `Box::into_raw` returns a non-null, properly aligned
        // pointer to the slice's first byte; we keep the len in sync
        // so the consumer can reconstruct the exact view. Ownership
        // transfers to the caller.
        let ptr = Box::into_raw(boxed);
        let data = ptr as *const u8;
        Self { data, len }
    }

    /// Borrowed view of the UTF-8 bytes. The returned `&str` lives
    /// only as long as the receiver.
    ///
    /// # Safety
    ///
    /// Not actually `unsafe` but the underlying pointer **must** be
    /// valid and point to well-formed UTF-8 — contract enforced by
    /// the Axle runtime.
    pub fn as_str(&self) -> &str {
        if self.data.is_null() || self.len <= 0 {
            return "";
        }
        // SAFETY: see the doc comment — the Axle runtime guarantees
        // validity of `(data, len)` and that the bytes are valid
        // UTF-8.
        unsafe {
            let bytes = slice::from_raw_parts(self.data, self.len as usize);
            std::str::from_utf8_unchecked(bytes)
        }
    }

    pub fn len(&self) -> usize {
        self.len.max(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Exception payload written through an `err: *mut AxleException`
/// out-parameter by any `native fn` declared `throws`.
///
/// Audit §8.4. The fields are `AxleString`s so the same ownership
/// rules apply: the runtime takes ownership of `kind` and
/// `message` when the callee signals an exception.
#[repr(C)]
pub struct AxleException {
    /// Fully-qualified Axle exception type, e.g. `"std/io::IOException"`.
    pub kind: AxleString,
    /// Human-readable message the runtime surfaces to the user.
    pub message: AxleString,
    /// Opaque handle for runtime-owned trace data (0 = none).
    pub trace_handle: i64,
}

impl AxleException {
    /// Build a generic `std/io::IOException`.
    pub fn io_exception(msg: &str) -> Self {
        Self {
            kind: AxleString::from_rust(
                axle_hir::stdlib_metadata::exception_class_name::IO_EXCEPTION.to_string(),
            ),
            message: AxleString::from_rust(msg.to_string()),
            trace_handle: 0,
        }
    }

    /// Build a `std/io::FileNotFoundException` preformatted with the path.
    pub fn file_not_found(path: &str) -> Self {
        Self {
            kind: AxleString::from_rust(
                axle_hir::stdlib_metadata::exception_class_name::FILE_NOT_FOUND.to_string(),
            ),
            message: AxleString::from_rust(format!("File not found: {}", path)),
            trace_handle: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axle_string_roundtrips_through_from_rust() {
        let s = AxleString::from_rust("hello".to_string());
        assert_eq!(s.as_str(), "hello");
        assert_eq!(s.len(), 5);
        assert!(!s.is_empty());
    }

    #[test]
    fn axle_string_empty_is_safe() {
        let s = AxleString {
            data: std::ptr::null(),
            len: 0,
        };
        assert_eq!(s.as_str(), "");
        assert!(s.is_empty());
    }

    #[test]
    fn axle_exception_io_shape() {
        let e = AxleException::io_exception("disk full");
        assert_eq!(e.kind.as_str(), "std/io::IOException");
        assert_eq!(e.message.as_str(), "disk full");
        assert_eq!(e.trace_handle, 0);
    }

    #[test]
    fn file_not_found_formats_path() {
        let e = AxleException::file_not_found("/etc/passwd");
        assert_eq!(e.kind.as_str(), "std/io::FileNotFoundException");
        assert_eq!(e.message.as_str(), "File not found: /etc/passwd");
    }
}

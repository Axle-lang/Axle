//! FFI marshalling primitives for `#[axle_native]` shims.
//!
//! Lives in `axle_runtime` because the ABI between codegen and
//! native code is the runtime's responsibility. Every
//! `#[axle_native]` callee in `axle_stdlib` (and `axle_runtime`
//! itself) imports `AxleString` / `AxleException` directly from
//! this module so the wire format is single-sourced.
//!
//! # ABI contract — single-pointer strings, ZST exception slot
//!
//! Codegen lowers `HirType::String` to a plain opaque `i8*` (see
//! `axle_codegen::hir_codegen::types::HirTypeMapper::map`). Returning
//! or accepting a multi-word aggregate (`{ ptr, len }`) by value
//! through `extern "C"` triggers Windows x64's hidden `sret` /
//! by-pointer ABI for ≥ 16-byte aggregates, which LLVM does **not**
//! match — it emits direct register passes. The two conventions
//! disagree silently and every call site crashes. Same trap is
//! documented for [`crate::ffi::StringStruct`] (out-param form);
//! [`AxleString`] is the single-ptr form codegen emits for
//! user-visible `native fn` signatures.
//!
//! Both types are therefore one pointer wide:
//! - [`AxleString`] is `#[repr(transparent)]` over `*const c_char`
//!   (null-terminated UTF-8, exactly 8 bytes — one register).
//! - [`AxleException`] is zero-sized. The pre-ABI marshalling design
//!   carried `err: *mut AxleException` out-parameters on every
//!   throwing native fn, but codegen does **not** push that
//!   argument at the call site. Reading the register at the
//!   corresponding slot would yield garbage, so the param is
//!   left unused (`_err`) on the Rust side and the type is sized
//!   to zero so any leftover `*err = ...` write degenerates to a
//!   no-op. Catchable throws flow through [`raise`] →
//!   `axle_native_throw` (see [`crate::exception`]) instead.
//!
//! Ownership contract for strings:
//! - A param `AxleString` is **borrowed** — the runtime retains
//!   the byte buffer and is responsible for freeing it.
//! - A returned `AxleString` is **transferred** — built with
//!   `libc::malloc` + null terminator; the runtime frees via
//!   `libc::free` once it drops the value.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::{CStr, CString};
use std::os::raw::c_char;

/// FFI string handle — a single pointer to a null-terminated UTF-8
/// byte sequence. See module-level doc for the ABI rationale.
#[repr(transparent)]
pub struct AxleString {
    ptr: *const c_char,
}

impl AxleString {
    /// An empty `AxleString` — owned, null-terminated, zero-length.
    /// Used widely as the post-exception placeholder return for
    /// shims with an `AxleString` return type.
    pub fn empty() -> Self {
        Self::from_rust(String::new())
    }

    /// Build an owned `AxleString` from a Rust `String`. Allocates
    /// with `libc::malloc` and null-terminates the buffer; ownership
    /// transfers to the Axle runtime, which frees via `libc::free`.
    ///
    /// Interior NUL bytes are rejected — they would silently truncate
    /// the C-string view. Callers that need to store binary data must
    /// use a different channel. If `s` contains a NUL byte this
    /// raises `IllegalArgumentException` and returns an empty string.
    pub fn from_rust(s: String) -> Self {
        if s.contains('\0') {
            raise(
                axle_common::lang::exception_name::ILLEGAL_ARGUMENT,
                "AxleString: interior NUL byte not permitted",
            );
            return Self::empty();
        }
        let mut bytes = s.into_bytes();
        bytes.push(0);
        // SAFETY: `libc::malloc` returns a pointer to `bytes.len()` writable
        // bytes when non-null. We copy the NUL-terminated byte sequence
        // verbatim and hand ownership to the caller.
        unsafe {
            let raw = libc::malloc(bytes.len()) as *mut c_char;
            if raw.is_null() {
                // Surface OOM as an Axle-visible exception rather than the
                // silent empty-string fallback the original sketch used. We
                // route through `IllegalStateException` until a dedicated
                // `OutOfMemoryError` class lands in `std/lang`.
                raise(
                    axle_common::lang::exception_name::ILLEGAL_STATE,
                    "AxleString: out of memory",
                );
                return Self {
                    ptr: std::ptr::null(),
                };
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr() as *const c_char, raw, bytes.len());
            Self { ptr: raw }
        }
    }

    /// Build an owned `AxleString` directly from a byte slice with a
    /// single allocation (malloc + memcpy + NUL) — no intermediate
    /// `String`, no UTF-8 validation. The caller guarantees the bytes
    /// are valid UTF-8; interior NUL is still rejected (it would
    /// truncate the C-string view), matching [`from_rust`]. This is
    /// the fast path for `StringBuilder.toString` and any read that
    /// has already validated its bytes.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        if bytes.contains(&0) {
            raise(
                axle_common::lang::exception_name::ILLEGAL_ARGUMENT,
                "AxleString: interior NUL byte not permitted",
            );
            return Self::empty();
        }
        // SAFETY: `malloc(len + 1)` gives `len + 1` writable bytes when
        // non-null; we copy `len` source bytes and write the trailing NUL.
        unsafe {
            let raw = libc::malloc(bytes.len() + 1) as *mut c_char;
            if raw.is_null() {
                raise(
                    axle_common::lang::exception_name::ILLEGAL_STATE,
                    "AxleString: out of memory",
                );
                return Self {
                    ptr: std::ptr::null(),
                };
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr() as *const c_char, raw, bytes.len());
            *raw.add(bytes.len()) = 0;
            Self { ptr: raw }
        }
    }

    /// Borrowed view of the UTF-8 bytes. Returns `""` on a null
    /// pointer and the replacement codepoint `"\u{FFFD}"` on invalid
    /// UTF-8 so callers can distinguish "empty" from "corrupt".
    pub fn as_str(&self) -> &str {
        if self.ptr.is_null() {
            return "";
        }
        // SAFETY: non-null ptr, null-terminated by the runtime
        // contract. UTF-8 validity is not asserted — corrupt input
        // surfaces the replacement sentinel instead of an empty
        // string so the boundary-layer corruption is visible.
        unsafe { std::str::from_utf8(CStr::from_ptr(self.ptr).to_bytes()).unwrap_or("\u{FFFD}") }
    }

    /// Byte length (not codepoint count). `strlen`-style — walks
    /// the buffer until the null terminator.
    pub fn len(&self) -> usize {
        if self.ptr.is_null() {
            return 0;
        }
        // SAFETY: null-termination guaranteed by the runtime contract.
        unsafe { CStr::from_ptr(self.ptr).to_bytes().len() }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// NOTE: `AxleString` deliberately does *not* implement `Drop`.
//
// The ABI overloads a single `#[repr(transparent)] *const c_char`
// shape for both owned-return values (`from_rust` → malloc'd buffer
// transferred to the caller across FFI) and borrowed-param values
// (foreign pointer the codegen still owns). Without a way for
// `drop` to know which side it's on at runtime, an unconditional
// `libc::free` would double-free on every parameter handed across
// FFI. The owned side is freed via the dedicated
// [`axle_string_free`] FFI symbol; codegen emits the call at
// scope-exit of every binding that received a `from_rust`-shaped
// value.

/// Free a libc-allocated string buffer that crossed the FFI boundary
/// as an owned `AxleString`. Codegen emits a call to this symbol at
/// the scope-exit of every binding that holds an `AxleString` return
/// from a `#[axle_native]` shim.
///
/// `ptr` must be either null (no-op) or a pointer returned by
/// [`AxleString::from_rust`]. Calling this on a borrowed
/// `AxleString` (a parameter the codegen still owns) is a double-free
/// — the contract belongs to the codegen-emitted call site.
///
/// # Safety
///
/// `ptr` is null OR was produced by `libc::malloc` inside
/// `AxleString::from_rust` (the only constructor that allocates).
/// No other site may have freed the buffer between then and now.
#[no_mangle]
pub unsafe extern "C" fn axle_string_free(ptr: *const c_char) {
    if !ptr.is_null() {
        // SAFETY: contract on the function — `ptr` came from the
        // `libc::malloc` in `AxleString::from_rust` and ownership
        // sits with this call site.
        libc::free(ptr as *mut libc::c_void);
    }
}

/// Zero-sized exception payload stub. See module-level doc for the
/// ABI rationale.
///
/// Every factory on this type is a *throw* — the moment a caller
/// invokes [`AxleException::raise`], [`AxleException::io_exception`]
/// or [`AxleException::file_not_found`], the payload routes through
/// [`raise`] which (a) emits the diagnostic to stderr, (b) stashes
/// the pair into the test-only thread-local accessible via
/// [`AxleException::last_raised`], and (c) hands off to
/// `axle_native_throw` so the codegen post-call check fires the
/// catch dispatch. The returned `Self` is a ZST — there's no
/// payload to inspect on the Rust side; the side effect *is* the
/// raise.
#[repr(C)]
#[derive(Default)]
pub struct AxleException;

impl AxleException {
    /// Raise an exception of an arbitrary class through the native
    /// throw bridge. The returned `Self` is a ZST stub — the actual
    /// side effect is the throw, not the construction.
    ///
    /// Takes `&str` for both arguments so call sites in
    /// `axle_stdlib/native/*.rs` don't need a trailing `.to_string()`
    /// on the class constant (`exception_class_name::IO_EXCEPTION`,
    /// already a `&'static str`) or on borrowed message slices.
    pub fn raise(kind: &str, message: &str) -> Self {
        raise(kind, message);
        Self
    }

    /// Build a generic `std/io::IOException`.
    pub fn io_exception(msg: &str) -> Self {
        raise(axle_common::lang::exception_name::IO_EXCEPTION, msg);
        Self
    }

    /// Build a `std/io::ParseException`.
    pub fn parse_exception(msg: &str) -> Self {
        raise(axle_common::lang::exception_name::PARSE_EXCEPTION, msg);
        Self
    }

    /// Build a `std/lang::NoSuchElementException`.
    pub fn no_such_element(msg: &str) -> Self {
        raise(axle_common::lang::exception_name::NO_SUCH_ELEMENT, msg);
        Self
    }

    /// Build a `std/lang::IndexOutOfBoundsException`.
    pub fn index_out_of_bounds(msg: &str) -> Self {
        raise(axle_common::lang::exception_name::INDEX_OUT_OF_BOUNDS, msg);
        Self
    }

    /// Build a `std/io::FileNotFoundException` preformatted with the path.
    pub fn file_not_found(path: &str) -> Self {
        raise(
            axle_common::lang::exception_name::FILE_NOT_FOUND,
            &format!("File not found: {}", path),
        );
        Self
    }

    /// Most recent `(class, message)` pair raised on this thread, or
    /// `None` if no exception has been raised since the last
    /// [`AxleException::reset_last_raised`]. Test-only readback — the
    /// production path is `axle_native_throw`.
    pub fn last_raised() -> Option<(String, String)> {
        last_raised::with(|s| s.clone())
    }

    /// Clear the thread-local raise slot.
    pub fn reset_last_raised() {
        last_raised::set(None);
    }
}

mod last_raised {
    //! Thread-local mirror of the most recently raised native
    //! exception. Stashing in a thread-local is a workaround for
    //! the ZST design: the actual `*err` write is a no-op, so unit
    //! tests can't read the kind/message back from the value
    //! itself.
    use std::cell::RefCell;

    thread_local! {
        static SLOT: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
    }

    pub fn with<R>(f: impl FnOnce(&Option<(String, String)>) -> R) -> R {
        SLOT.with(|s| f(&s.borrow()))
    }

    pub fn set(v: Option<(String, String)>) {
        SLOT.with(|s| *s.borrow_mut() = v);
    }
}

/// Surface a native-side error through the runtime throw path
/// **and** stash the payload in the test-only thread-local.
///
/// Routes through `axle_native_throw` (declared in
/// [`crate::exception`]), which (a) looks the class id up in the
/// registry codegen populates at `main`-startup, (b) eprintln's the
/// diagnostic so end users see it, and (c) stashes a placeholder in
/// the thread-local exception slot so the next `axle_has_exception`
/// poll fires the catch dispatch.
pub fn raise(class: &str, message: &str) {
    // Test-only mirror — production callers only observe the throw via
    // `axle_native_throw`. Allocating two `String`s for every release-mode
    // raise is gratuitous, gate it on `cfg(test)` (this crate's own tests)
    // or the `test-mirror` feature (downstream crates' tests, e.g. axle_stdlib).
    #[cfg(any(test, feature = "test-mirror"))]
    last_raised::set(Some((class.to_string(), message.to_string())));
    // `unwrap_or_default()` (not `expect`) — a panic here would
    // unwind across the `extern "C"` boundary (UB).
    let class_c = CString::new(class).unwrap_or_default();
    let msg_c = CString::new(message).unwrap_or_default();
    // SAFETY: `class_c` and `msg_c` are freshly-built `CString`s
    // that outlive the call; `axle_native_throw` reads NUL-terminated
    // bytes and does not retain the buffers.
    unsafe {
        crate::exception::axle_native_throw(class_c.as_ptr(), msg_c.as_ptr());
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
            ptr: std::ptr::null(),
        };
        assert_eq!(s.as_str(), "");
        assert_eq!(s.len(), 0);
        assert!(s.is_empty());
    }

    #[test]
    fn axle_string_rejects_interior_nul() {
        // Interior NULs are not silently stripped — they raise
        // IllegalArgumentException and return an empty string so
        // callers always get a valid (if empty) AxleString back.
        let s = AxleString::from_rust("a\0b".to_string());
        assert!(
            s.is_empty(),
            "expected empty string on NUL rejection, got {:?}",
            s.as_str()
        );
        let raised = AxleException::last_raised();
        assert!(
            raised
                .as_ref()
                .map(|(c, _)| c.contains("IllegalArgumentException"))
                .unwrap_or(false),
            "expected IllegalArgumentException, got {:?}",
            raised
        );
        AxleException::reset_last_raised();
    }

    #[test]
    fn as_str_returns_replacement_on_invalid_utf8() {
        // Build a NUL-terminated buffer with deliberately invalid
        // UTF-8 bytes (lone continuation + truncated 2-byte lead).
        let bytes = [0xFFu8, 0xFE, 0xC2, 0x00];
        let s = AxleString {
            ptr: bytes.as_ptr() as *const c_char,
        };
        assert_eq!(s.as_str(), "\u{FFFD}");
    }

    #[test]
    fn axle_string_is_one_pointer_wide() {
        // ABI invariant. If this breaks, every native FFI call
        // returning a string segfaults on Windows x64.
        assert_eq!(
            std::mem::size_of::<AxleString>(),
            std::mem::size_of::<*const c_char>()
        );
    }

    #[test]
    fn raise_round_trips_through_last_raised() {
        AxleException::reset_last_raised();
        let _ = AxleException::raise("MyError", "bad input");
        let raised = AxleException::last_raised().expect("expected throw");
        assert_eq!(raised.0, "MyError");
        assert_eq!(raised.1, "bad input");
        AxleException::reset_last_raised();
    }

    #[test]
    fn axle_exception_is_zero_sized() {
        // ABI invariant. Non-zero size would re-introduce the unsafe
        // write through a garbage `*mut AxleException` from codegen.
        assert_eq!(std::mem::size_of::<AxleException>(), 0);
    }
}

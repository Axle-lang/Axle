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
//! # Length header
//!
//! The single pointer points at the **first payload byte**, but every
//! string is allocated with an `i64` byte-length header in the 8 bytes
//! **before** it (`ptr - 8`) and a trailing NUL after it:
//! `[ i64 len | bytes… | NUL ]`. This makes `length` / `byteAt` O(1)
//! (a plain `i64` load, not a `strlen` scan) while keeping the FFI shape
//! a single pointer — so the Windows by-value-aggregate ABI above is
//! never triggered. The NUL keeps the payload a valid C string. All
//! string buffers go through [`alloc_string`]; [`axle_string_free`]
//! recovers the libc base by subtracting the header.
//!
//! Ownership contract for strings:
//! - A param `AxleString` is **borrowed** — the runtime retains
//!   the byte buffer and is responsible for freeing it.
//! - A returned `AxleString` is **transferred** — built by
//!   [`alloc_string`] (header + bytes + NUL); the runtime frees via
//!   [`axle_string_free`] once it drops the value.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::CString;
use std::os::raw::c_char;

/// Byte size of the length header that precedes every string payload.
const HEADER: usize = axle_common::limits::STRING_HEADER_SIZE as usize;

/// Allocate a length-prefixed, NUL-terminated string buffer and return a
/// pointer to its **first data byte**.
///
/// Layout: `[ i64 byte_len | bytes… | NUL ]`. The returned pointer is
/// `base + HEADER`, so the byte length is an O(1) `i64` load at `ptr - 8`
/// and [`axle_string_free`] recovers the libc base by subtracting the
/// header. The trailing NUL keeps the payload usable as a C string
/// (`printf %s`, libc). Returns null after raising on OOM.
///
/// # Safety
/// The caller takes ownership of the returned buffer; it must be released
/// exactly once via [`axle_string_free`] (never `libc::free` on the data
/// pointer, which would miss the header). `bytes` must not be retained.
pub(crate) unsafe fn alloc_string(bytes: &[u8]) -> *const c_char {
    let ptr = alloc_string_raw(bytes);
    if ptr.is_null() {
        // Surface OOM as a catchable Axle exception (matching the arena /
        // shared allocators) rather than returning garbage.
        raise(
            axle_common::lang::exception_name::ILLEGAL_STATE,
            "AxleString: out of memory",
        );
    }
    ptr
}

/// Layout-only variant of [`alloc_string`] that returns null on OOM
/// **without** raising. Used by the exception-throw bridge, where raising
/// would recurse back into the throw path. The header / NUL layout is
/// identical, so the buffer is released the same way (`free(ptr - 8)`).
///
/// # Safety
/// Same contract as [`alloc_string`].
pub(crate) unsafe fn alloc_string_raw(bytes: &[u8]) -> *const c_char {
    let total = HEADER + bytes.len() + 1;
    let base = libc::malloc(total) as *mut u8;
    if base.is_null() {
        return std::ptr::null();
    }
    // Native-endian `i64` length header — read back as a plain `i64` load
    // at `ptr - 8` by codegen and by [`AxleString::len`].
    *(base as *mut i64) = bytes.len() as i64;
    let data = base.add(HEADER);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
    *data.add(bytes.len()) = 0;
    data as *const c_char
}

/// FFI string handle — a single pointer to the first byte of a
/// length-prefixed, null-terminated UTF-8 payload (`[ i64 len | bytes |
/// NUL ]`, pointer at the bytes; length at `ptr - 8`). One pointer wide,
/// so the FFI representation is unchanged — see the module-level doc for
/// the Windows-ABI rationale.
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

    /// Build an owned `AxleString` from a Rust `String` via
    /// [`alloc_string`] (length header + bytes + NUL); ownership transfers
    /// to the Axle runtime, which frees via [`axle_string_free`] (it
    /// subtracts the header to recover the libc base — never call
    /// `libc::free` on the data pointer directly).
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
        // SAFETY: `alloc_string` mallocs the header + bytes + NUL and hands
        // ownership to the caller (freed via `axle_string_free`).
        Self {
            ptr: unsafe { alloc_string(s.as_bytes()) },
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
        // SAFETY: `alloc_string` writes the header + bytes + NUL in one
        // allocation; ownership transfers to the caller.
        Self {
            ptr: unsafe { alloc_string(bytes) },
        }
    }

    /// Borrowed view of the UTF-8 bytes. Returns `""` on a null
    /// pointer and the replacement codepoint `"\u{FFFD}"` on invalid
    /// UTF-8 so callers can distinguish "empty" from "corrupt".
    pub fn as_str(&self) -> &str {
        if self.ptr.is_null() {
            return "";
        }
        let len = self.len();
        // SAFETY: header invariant — `len` UTF-8 bytes follow `ptr`
        // (built by `alloc_string`). UTF-8 validity is not asserted —
        // corrupt input surfaces the replacement sentinel instead of an
        // empty string so boundary-layer corruption stays visible.
        let bytes = unsafe { std::slice::from_raw_parts(self.ptr as *const u8, len) };
        std::str::from_utf8(bytes).unwrap_or("\u{FFFD}")
    }

    /// Byte length (not codepoint count) — an O(1) `i64` load of the
    /// length header at `ptr - 8`, not a `strlen` scan.
    pub fn len(&self) -> usize {
        if self.ptr.is_null() {
            return 0;
        }
        // SAFETY: header invariant — `alloc_string` wrote the `i64` length
        // 8 bytes before the data pointer (malloc is ≥ 8-aligned).
        let raw = unsafe { *(self.ptr.sub(HEADER) as *const i64) };
        // Clamp negatives to 0: a valid header is always ≥ 0, so a
        // negative value means a corrupt / non-`alloc_string` buffer.
        // Without the clamp `as_str`'s `from_raw_parts(ptr, len)` would
        // build an out-of-range slice (UB). Defence in depth — never hit
        // by a well-formed string.
        raw.max(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// O(1) byte length of an Axle `string` — a load of the `i64` length
/// header at `ptr - 8`, not a `strlen` scan. The runtime ABI entry point
/// stdlib `.axle` text code binds to (`@link_name("axle_string_byte_len")`)
/// so `length` / `byteAt` / `StringBuilder` / the hand-rolled parsers read
/// a byte count in constant time. Returns 0 on null and clamps a corrupt
/// negative header to 0 (mirrors [`AxleString::len`]).
///
/// The byte length lives in the runtime because the runtime owns the
/// string layout (`alloc_string`) — same home as [`axle_string_free`],
/// which also addresses the header.
///
/// # Safety
/// `ptr` is null OR a data pointer from [`alloc_string`] (the only string
/// allocator), so the `i64` header 8 bytes before it is valid and aligned.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_string_byte_len(ptr: *const c_char) -> i64 {
    if ptr.is_null() {
        return 0;
    }
    // SAFETY: header invariant — the `i64` length sits 8 bytes before the
    // data pointer (`alloc_string`; malloc is ≥ 8-aligned).
    let raw = unsafe { *(ptr.sub(HEADER) as *const i64) };
    raw.max(0)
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
/// `ptr` must be either null (no-op) or a data pointer produced by
/// [`alloc_string`] (the sole string allocator). Calling this on a
/// borrowed `AxleString` (a parameter the codegen still owns) is a
/// double-free — the contract belongs to the codegen-emitted call site.
/// The libc allocation begins at the length header, `8` bytes before the
/// data pointer.
///
/// # Safety
///
/// `ptr` is null OR was produced by [`alloc_string`]. No other site may
/// have freed the buffer between then and now.
#[no_mangle]
pub unsafe extern "C" fn axle_string_free(ptr: *const c_char) {
    if !ptr.is_null() {
        // SAFETY: contract on the function — `ptr` is a data pointer from
        // `alloc_string`; the libc allocation begins at the length header,
        // `HEADER` bytes before it.
        libc::free(ptr.sub(HEADER) as *mut libc::c_void);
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
        // Header-prefixed buffer: `[ i64 len=3 | 0xFF 0xFE 0xC2 | NUL ]`,
        // pointer at the bytes. `len()` reads the header, `as_str` sees
        // the deliberately invalid UTF-8 and yields the replacement.
        let mut buf = [0u8; HEADER + 4];
        buf[..HEADER].copy_from_slice(&3i64.to_ne_bytes());
        buf[HEADER..HEADER + 3].copy_from_slice(&[0xFF, 0xFE, 0xC2]);
        let s = AxleString {
            ptr: unsafe { buf.as_ptr().add(HEADER) } as *const c_char,
        };
        assert_eq!(s.len(), 3);
        assert_eq!(s.as_str(), "\u{FFFD}");
    }

    #[test]
    fn axle_string_byte_len_reads_header_and_handles_null() {
        let s = AxleString::from_rust("héllo".to_string()); // 'é' is 2 bytes → 6
        assert_eq!(axle_string_byte_len(s.ptr), 6);
        assert_eq!(s.len(), 6);
        assert_eq!(axle_string_byte_len(std::ptr::null()), 0);
        // SAFETY: `s.ptr` came from `alloc_string` via `from_rust`.
        unsafe { axle_string_free(s.ptr) };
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

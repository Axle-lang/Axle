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
//! disagree silently and every call site crashes. [`AxleString`] is
//! therefore the single-ptr form codegen emits for user-visible
//! `extern "C" fn` signatures.
//!
//! Both types are therefore one pointer wide:
//! - [`AxleString`] is `#[repr(transparent)]` over `*const c_char`
//!   (null-terminated UTF-8, exactly 8 bytes — one register).
//! - [`AxleException`] is zero-sized. The pre-ABI marshalling design
//!   carried `err: *mut AxleException` out-parameters on every
//!   throwing extern "C" fn, but codegen does **not** push that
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

use std::os::raw::c_char;

mod exception;
pub use exception::raise;

// `axle_string_free` lives in `string_free` so one body serves both the
// staticlib symbol and the inlinable bitcode `axle_codegen` folds into user
// code (the owned-string drop fast path). `string_free` re-states its header
// constants as literals (it must build standalone); the asserts tie them back
// to the canonical limits so a divergence fails the build.
mod string_free;
pub use string_free::axle_string_free;
const _: () = assert!(string_free::HEADER == axle_common::limits::STRING_HEADER_SIZE as usize);
const _: () = assert!(string_free::STATIC_LEN_TAG == axle_common::limits::STRING_STATIC_LEN_TAG);
// The total a release keys its size class on. It is the one constant here that
// is not merely read back but *computed* on both ends — the allocation adds it,
// this leaf adds it again from the length header — so a divergence would not
// show as a wrong value but as a block returned to a class that promises more
// room than it has, on the lengths that straddle a class boundary.
const _: () = assert!(
    string_free::ALLOC_OVERHEAD == axle_common::limits::STRING_ALLOC_OVERHEAD_BYTES as usize
);

// `axle_string_byte_len` — the O(1) header read — is likewise single-sourced in
// `string_len` so the one body serves both the staticlib symbol and the
// inlinable IR leaf folded into user code.
mod string_len;
pub use string_len::axle_string_byte_len;
const _: () = assert!(string_len::HEADER == axle_common::limits::STRING_HEADER_SIZE as usize);
const _: () = assert!(string_len::STATIC_LEN_TAG == axle_common::limits::STRING_STATIC_LEN_TAG);

// `axle_string_byte_at` — the bounds-checked byte read `String.byteAt`
// needs — is likewise single-sourced in `byte_at` so the one body serves
// both the staticlib symbol and the inlinable IR leaf folded into user code.
mod byte_at;
pub use byte_at::axle_string_byte_at;
const _: () = assert!(byte_at::HEADER == axle_common::limits::STRING_HEADER_SIZE as usize);
const _: () = assert!(byte_at::STATIC_LEN_TAG == axle_common::limits::STRING_STATIC_LEN_TAG);

// `axle_string_char_count_prefix` — the UTF-8 codepoint count backing
// `String.length` / `indexOf` / `substring` — reuses `string_len`'s
// `HEADER` / `STATIC_LEN_TAG` directly (see `char_count`'s module doc), so
// the assertions above already cover it — no separate pair needed here.
mod char_count;
pub use char_count::axle_string_char_count_prefix;

// `axle_string_concat_n` — the O(N) variadic join backing a `+`-chain /
// interpolation. Builds on `AxleString`'s single-allocation `build`, so it
// needs no header constants of its own.
mod string_concat;
pub use string_concat::axle_string_concat_n;

// `axle_string_clone` — the acquisition copy a container makes of a `string`
// element so it never holds the caller's buffer. Reads its length through
// `string_len`'s leaf and allocates through `AxleString::build`, so it needs no
// header constants of its own.
mod string_clone;
pub use string_clone::axle_string_clone;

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
    let data = alloc_string_uninit(bytes.len());
    if data.is_null() {
        return std::ptr::null();
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
    data as *const c_char
}

/// Allocate a string buffer of exactly `len` payload bytes and return a
/// pointer to its (uninitialised) payload, with the length header and the
/// trailing NUL already written. The caller MUST fill all `len` bytes
/// before the string is observed. Returns null on OOM. The single owner of
/// the `[ i64 len | bytes | NUL ]` layout — both [`alloc_string_raw`] (copy
/// from a slice) and [`AxleString::build`] (fill in place) go through it.
///
/// # Safety
/// Same contract as [`alloc_string`]: the result is freed exactly once via
/// [`axle_string_free`]; the `len` payload bytes are written before any read.
pub(crate) unsafe fn alloc_string_uninit(len: usize) -> *mut u8 {
    // Reject a `len` whose header + NUL would overflow `usize` (and exceed
    // the `isize::MAX` allocation ceiling) before it wraps to a tiny malloc
    // that the NUL write would then overrun. Unreachable for any real
    // string; the guard makes a corrupt/attacker-influenced `len` a null
    // return, not a heap overrun. The bound is shared with codegen's inlined
    // clone fast path, which routes anything above it here — so it lives in
    // `axle_common::limits`, not at either site.
    if len as u64 > axle_common::limits::STRING_MAX_PAYLOAD_BYTES {
        return std::ptr::null_mut();
    }
    // `HEADER + len + 1`, spelled once in `axle_common::limits`: this total is
    // the recycler's size class, and a site that computes it a byte differently
    // keys a different class for exactly the lengths that straddle a boundary.
    let total = len + axle_common::limits::STRING_ALLOC_OVERHEAD_BYTES as usize;
    // The thread-local recycler, not `libc::malloc`: this is the single
    // allocation site of the string layout, and `axle_string_free` is its
    // single release, so both ends of every buffer go through the same size
    // classes — the invariant that makes a recycled block physically as large
    // as its class claims. It returns null on failure exactly as `malloc` did,
    // which is what keeps an OOM a raised `IllegalStateException`.
    let base = crate::string_cache::axle_string_pool_alloc(total);
    if base.is_null() {
        return std::ptr::null_mut();
    }
    // Native-endian `i64` length header — read back as a plain `i64` load
    // at `ptr - 8` by codegen and by [`AxleString::len`].
    *(base as *mut i64) = len as i64;
    let data = base.add(HEADER);
    *data.add(len) = 0;
    data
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
            // Return the null sentinel directly rather than routing through
            // `empty()` (which allocates): a second OOM there would clobber
            // the `IllegalArgumentException` the caller is about to catch —
            // the same precaution `build` takes.
            return Self {
                ptr: std::ptr::null(),
            };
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
            // Null sentinel directly (see `from_rust`) — never re-allocate
            // on the error path and risk clobbering the raised exception.
            return Self {
                ptr: std::ptr::null(),
            };
        }
        // SAFETY: `alloc_string` writes the header + bytes + NUL in one
        // allocation; ownership transfers to the caller.
        Self {
            ptr: unsafe { alloc_string(bytes) },
        }
    }

    /// Build an owned `AxleString` of exactly `len` payload bytes, filled in
    /// place by `fill` — a single allocation and a single pass, with no
    /// intermediate scratch buffer, no UTF-8 validation, and no NUL scan.
    /// `fill` MUST write all `len` bytes and the caller guarantees they are
    /// valid, NUL-free UTF-8 (e.g. repeating / joining strings that already
    /// satisfy the invariant). This is the fast path for builders that would
    /// otherwise fill a scratch `i8[]` and re-copy it through `from_bytes`.
    pub fn build(len: usize, fill: impl FnOnce(&mut [u8])) -> Self {
        if len == 0 {
            return Self::empty();
        }
        // SAFETY: `alloc_string_uninit` reserves header + len + NUL; `fill`
        // writes exactly `len` bytes into the payload slice before the
        // string is observed, and ownership of the buffer transfers here.
        unsafe {
            let data = alloc_string_uninit(len);
            if data.is_null() {
                // Raise once and return the null sentinel directly — routing
                // through `empty()` (which allocates) could fail and raise a
                // second OOM, clobbering the exception the caller will catch.
                raise(
                    axle_common::lang::exception_name::ILLEGAL_STATE,
                    "AxleString: out of memory",
                );
                return Self {
                    ptr: std::ptr::null(),
                };
            }
            fill(std::slice::from_raw_parts_mut(data, len));
            Self {
                ptr: data as *const c_char,
            }
        }
    }

    /// Borrowed view of the UTF-8 bytes. Returns `""` on a null
    /// pointer and the replacement codepoint `"\u{FFFD}"` on invalid
    /// UTF-8 so callers can distinguish "empty" from "corrupt".
    /// Hand the string's pointer off as an `i64` — the widened
    /// `Future<string>` payload an IO future resolves to. Ownership
    /// transfers to the consumer (the await side reads it as a
    /// regular Axle string).
    pub fn into_raw_i64(self) -> i64 {
        // No `Drop` impl exists on `AxleString` (the Axle side owns
        // the buffer's lifecycle), so handing the pointer out is a
        // plain read.
        self.ptr as i64
    }

    /// Borrowed UTF-8 view of the `len` payload bytes. Returns `""` on a
    /// null pointer. On invalid UTF-8 it returns the valid prefix (the
    /// bytes up to the first ill-formed sequence) rather than discarding
    /// the whole payload — corruption truncates the view, it does not
    /// erase it.
    pub fn as_str(&self) -> &str {
        if self.ptr.is_null() {
            return "";
        }
        let len = self.len();
        // SAFETY: header invariant — `len` bytes follow `ptr` (built by
        // `alloc_string`). UTF-8 validity is checked below, not assumed.
        let bytes = unsafe { std::slice::from_raw_parts(self.ptr as *const u8, len) };
        match std::str::from_utf8(bytes) {
            Ok(s) => s,
            // On invalid UTF-8, return the valid prefix rather than
            // collapsing the entire payload to a single replacement char:
            // the bytes up to `valid_up_to()` are guaranteed well-formed
            // UTF-8, so this borrow is sound and preserves as much of the
            // string as the corruption allows. An empty prefix (corruption
            // at byte 0) yields `""`, still distinguishable from a genuine
            // empty string only by callers that check `len()` — but no
            // longer silently discards a long valid prefix.
            Err(e) => {
                let valid = e.valid_up_to();
                // SAFETY: `bytes[..valid]` is valid UTF-8 by the contract
                // of `Utf8Error::valid_up_to`.
                unsafe { std::str::from_utf8_unchecked(&bytes[..valid]) }
            }
        }
    }

    /// Borrowed raw payload bytes — an O(1) view of the `len` bytes after
    /// `ptr`, with **no UTF-8 validation** (unlike [`as_str`], which scans
    /// the whole payload). For consumers that move bytes verbatim and do
    /// not interpret them as text — e.g. writing a string to a socket,
    /// where a per-call validation of a large payload is pure waste.
    pub fn as_bytes(&self) -> &[u8] {
        if self.ptr.is_null() {
            return &[];
        }
        let len = self.len();
        // SAFETY: header invariant — `len` bytes follow `ptr` (built by
        // `alloc_string` / `build`); the borrow is tied to `&self`.
        unsafe { std::slice::from_raw_parts(self.ptr as *const u8, len) }
    }

    /// Byte length (not codepoint count) — an O(1) `i64` load of the
    /// length header at `ptr - 8`, not a `strlen` scan. Single-sourced
    /// through [`string_len::axle_string_byte_len`] (also the inlinable
    /// native-IR leaf), so the null-guard + header-mask + clamp live once.
    pub fn len(&self) -> usize {
        string_len::axle_string_byte_len(self.ptr) as usize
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
    fn axle_string_build_fills_payload_in_place() {
        // `build` allocates `len` bytes once and hands the payload to the
        // closure; the result must read back exactly what was written, with
        // the correct length and a usable `as_bytes` view (no validation).
        let s = AxleString::build(6, |buf| {
            for (i, b) in buf.iter_mut().enumerate() {
                *b = b'a' + i as u8;
            }
        });
        assert_eq!(s.len(), 6);
        assert_eq!(s.as_bytes(), b"abcdef");
        assert_eq!(s.as_str(), "abcdef");
    }

    #[test]
    fn axle_string_build_zero_len_is_empty() {
        let s = AxleString::build(0, |_| unreachable!("zero-len fill must not run"));
        assert!(s.is_empty());
        assert_eq!(s.as_bytes(), b"");
    }

    #[test]
    fn test_as_str_on_large_invalid_payload_preserves_valid_prefix() {
        // A long valid ASCII prefix followed by a lone UTF-8 continuation
        // byte (0x80) is invalid UTF-8. `as_str` must return the valid
        // prefix, not collapse the whole 200-byte payload to a single
        // replacement char.
        const PREFIX_LEN: usize = 200;
        let s = AxleString::build(PREFIX_LEN + 1, |buf| {
            for b in buf[..PREFIX_LEN].iter_mut() {
                *b = b'a';
            }
            // 0x80 is a continuation byte with no leading byte — invalid.
            buf[PREFIX_LEN] = 0x80;
        });
        let view = s.as_str();
        assert_eq!(view.len(), PREFIX_LEN, "valid prefix must be preserved");
        assert!(view.bytes().all(|b| b == b'a'));
    }

    #[test]
    fn test_as_str_invalid_at_first_byte_is_empty_not_replacement() {
        // Corruption at byte 0 yields an empty prefix — not a 1-char
        // replacement that masquerades as content.
        let s = AxleString::build(1, |buf| buf[0] = 0xFF);
        assert_eq!(s.as_str(), "");
    }

    #[test]
    fn axle_string_as_bytes_matches_payload() {
        let s = AxleString::from_rust("héllo".to_string());
        // Raw bytes — UTF-8 encoded, length in bytes (é is 2 bytes).
        assert_eq!(s.as_bytes(), "héllo".as_bytes());
        assert_eq!(s.as_bytes().len(), s.len());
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
    fn as_str_returns_valid_prefix_on_invalid_utf8() {
        // Header-prefixed buffer: `[ i64 len=4 | 'h' 'i' 0xFF 0xFE | NUL ]`,
        // pointer at the bytes. `len()` reads the header; `as_str` returns
        // the valid UTF-8 prefix ("hi") up to the first ill-formed byte,
        // not a single replacement char that erases the whole payload.
        let mut buf = [0u8; HEADER + 5];
        buf[..HEADER].copy_from_slice(&4i64.to_ne_bytes());
        buf[HEADER..HEADER + 4].copy_from_slice(&[b'h', b'i', 0xFF, 0xFE]);
        let s = AxleString {
            ptr: unsafe { buf.as_ptr().add(HEADER) } as *const c_char,
        };
        assert_eq!(s.len(), 4);
        assert_eq!(s.as_str(), "hi");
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
    fn axle_string_byte_at_bounds_checks_and_handles_null() {
        let s = AxleString::from_rust("é".to_string()); // 2 bytes: 0xC3 0xA9
        assert_eq!(axle_string_byte_at(s.ptr, 0), 0xC3);
        assert_eq!(axle_string_byte_at(s.ptr, 1), 0xA9);
        assert_eq!(axle_string_byte_at(s.ptr, 2), -1, "at length is OOB");
        assert_eq!(axle_string_byte_at(s.ptr, -1), -1, "negative index");
        assert_eq!(axle_string_byte_at(std::ptr::null(), 0), -1);
        // SAFETY: `s.ptr` came from `alloc_string` via `from_rust`.
        unsafe { axle_string_free(s.ptr) };
    }

    #[test]
    fn axle_string_char_count_prefix_counts_codepoints_and_handles_null() {
        // "héllo" = h é(2 bytes) l l o = 6 bytes, 5 characters.
        let s = AxleString::from_rust("héllo".to_string());
        assert_eq!(axle_string_char_count_prefix(s.ptr, 6), 5);
        // First 3 bytes are h + é (é is 2 bytes: 0xC3 0xA9), so only two
        // codepoints *begin* within the prefix — byte 2 is é's continuation.
        assert_eq!(
            axle_string_char_count_prefix(s.ptr, 3),
            2,
            "counts codepoints beginning within the byte prefix"
        );
        assert_eq!(
            axle_string_char_count_prefix(s.ptr, 99),
            5,
            "clamps to length"
        );
        assert_eq!(axle_string_char_count_prefix(s.ptr, -1), 0, "floors at 0");
        assert_eq!(axle_string_char_count_prefix(std::ptr::null(), 6), 0);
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

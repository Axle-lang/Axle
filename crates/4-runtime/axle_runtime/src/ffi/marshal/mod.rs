//! FFI marshalling primitives for `#[axle_native]` shims.
//!
//! Lives in `axle_runtime` because the ABI between codegen and native code is
//! the runtime's responsibility; every `#[axle_native]` callee imports
//! `AxleString` / `AxleException` from here so the wire format is
//! single-sourced.
//!
//! # ABI contract — single-pointer strings, ZST exception slot
//!
//! Codegen lowers `HirType::String` to an opaque `i8*`. Passing a multi-word
//! aggregate (`{ ptr, len }`) by value through `extern "C"` would trigger
//! Windows x64's hidden `sret` / by-pointer ABI for ≥ 16-byte aggregates, which
//! LLVM does **not** match (it emits direct register passes) — the two
//! conventions disagree silently and every call site crashes. [`AxleString`] is
//! therefore the single-pointer form codegen emits.
//!
//! Both types are one pointer wide:
//! - [`AxleString`] is `#[repr(transparent)]` over `*const c_char`
//!   (null-terminated UTF-8, exactly 8 bytes — one register).
//! - [`AxleException`] is zero-sized: codegen does **not** push the
//!   `err: *mut AxleException` out-parameter a throwing `extern "C" fn` would
//!   carry, so the param stays unused (`_err`) and the type is sized to zero so
//!   any leftover `*err = …` write is a no-op. Catchable throws flow through
//!   [`raise`] → `axle_native_throw` (see [`crate::exception`]).
//!
//! # Length header
//!
//! The pointer addresses the **first payload byte**; every string carries an
//! `i64` byte-length header in the 8 bytes before it (`ptr - 8`) and a trailing
//! NUL: `[ i64 len | bytes… | NUL ]`. That makes `length` / `byteAt` O(1) (an
//! `i64` load, not a `strlen` scan) while keeping the FFI shape a single
//! pointer, so the Windows aggregate ABI is never triggered. All buffers go
//! through [`alloc_string`]; [`axle_string_free`] recovers the libc base by
//! subtracting the header.
//!
//! Ownership:
//! - A param `AxleString` is **borrowed** — the runtime retains and frees it.
//! - A returned `AxleString` is **transferred** — built by [`alloc_string`]; the
//!   runtime frees it via [`axle_string_free`] once it drops the value.
//! - Neither side gives `AxleString` a `Drop`: one `#[repr(transparent)]`
//!   pointer serves both directions, so `drop` cannot tell which side it is on
//!   and an unconditional `libc::free` would double-free every borrowed param.
//!   Codegen frees the owned side with [`axle_string_free`] at scope-exit of a
//!   `from_rust`-shaped binding.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::ffi::c_char;
use core::{ptr, slice, str};

use axle_common::lang::exception_name;
use axle_common::limits;

use crate::string_cache;

mod exception;
pub use exception::raise;

// `axle_string_free` lives in `string_free` so one body serves both the
// staticlib symbol and the bitcode `axle_codegen` folds in (the owned-string
// drop fast path). That leaf re-states its header constants as literals to
// build standalone; the asserts tie them to the canonical limits.
mod string_free;
pub use string_free::axle_string_free;
pub(crate) use string_free::PoolBlock;
const _: () = assert!(string_free::HEADER == limits::STRING_HEADER_SIZE as usize);
const _: () = assert!(string_free::STATIC_LEN_TAG == limits::STRING_STATIC_LEN_TAG);
// The total a release keys its size class on — computed on both ends (the
// allocation adds it, this leaf adds it again from the length header), so a
// divergence returns a block to a class promising more room than it has, on
// lengths that straddle a class boundary.
const _: () = assert!(string_free::ALLOC_OVERHEAD == limits::STRING_ALLOC_OVERHEAD_BYTES as usize);

// `axle_string_byte_len` — the O(1) header read — is likewise single-sourced in
// `string_len` so the one body serves both the staticlib symbol and the
// inlinable IR leaf folded into user code.
mod string_len;
pub use string_len::axle_string_byte_len;
const _: () = assert!(string_len::HEADER == limits::STRING_HEADER_SIZE as usize);
const _: () = assert!(string_len::STATIC_LEN_TAG == limits::STRING_STATIC_LEN_TAG);

// `axle_string_byte_at` — the bounds-checked byte read `String.byteAt`
// needs — is likewise single-sourced in `byte_at` so the one body serves
// both the staticlib symbol and the inlinable IR leaf folded into user code.
mod byte_at;
pub use byte_at::axle_string_byte_at;
const _: () = assert!(byte_at::HEADER == limits::STRING_HEADER_SIZE as usize);
const _: () = assert!(byte_at::STATIC_LEN_TAG == limits::STRING_STATIC_LEN_TAG);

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

/// Why a string buffer was not allocated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BufferRefusal {
    /// The payload, with its header and NUL, is more than one allocation may hold
    /// on any machine.
    TooLong,
    /// This machine had no block to give.
    OutOfMemory,
}

impl BufferRefusal {
    /// The `IllegalStateException` text of the refusal.
    fn message(self) -> &'static str {
        match self {
            Self::TooLong => "AxleString: the text is longer than a string can hold",
            Self::OutOfMemory => "AxleString: out of memory",
        }
    }

    /// Raise it, and answer the null every caller hands back beside the raise.
    /// Null rather than [`AxleString::empty`], which allocates: a second refusal
    /// would clobber the exception about to be caught.
    fn raise(self) -> *const c_char {
        raise(exception_name::ILLEGAL_STATE, self.message());
        ptr::null()
    }
}

/// The `IllegalArgumentException` text for a payload holding a NUL byte, which
/// would cut the C-string view short. Public so a shim that owns a buffer the
/// constructors never see (a child's captured output, say) raises the same
/// class with the same message.
pub const INTERIOR_NUL_MESSAGE: &str = "AxleString: interior NUL byte not permitted";

/// Byte size of the length header that precedes every string payload.
const HEADER: usize = limits::STRING_HEADER_SIZE as usize;

/// Allocate a length-prefixed, NUL-terminated string buffer and return a
/// pointer to its **first data byte**.
///
/// Layout: `[ i64 byte_len | bytes… | NUL ]`. The returned pointer is
/// `base + HEADER`, so the byte length is an O(1) `i64` load at `ptr - 8`
/// and [`axle_string_free`] recovers the libc base by subtracting the
/// header. The trailing NUL keeps the payload usable as a C string
/// (`printf %s`, libc). Returns null after raising a [`BufferRefusal`].
///
/// # Safety
/// The caller takes ownership of the returned buffer; it must be released
/// exactly once via [`axle_string_free`] (never `libc::free` on the data
/// pointer, which would miss the header). `bytes` must not be retained.
pub(crate) unsafe fn alloc_string(bytes: &[u8]) -> *const c_char {
    copy_into_fresh(bytes).unwrap_or_else(BufferRefusal::raise)
}

/// Layout-only variant of [`alloc_string`] that returns null on a refusal
/// **without** raising. Used by the exception-throw bridge, where raising
/// would recurse back into the throw path. The header / NUL layout is
/// identical, so the buffer is released the same way: through
/// [`axle_string_free`], which returns it to the string-buffer recycler. Never
/// through `libc::free`, which would hand the recycler's size class a block
/// it did not take.
///
/// # Safety
/// Same contract as [`alloc_string`].
pub(crate) unsafe fn alloc_string_raw(bytes: &[u8]) -> *const c_char {
    copy_into_fresh(bytes).unwrap_or(ptr::null())
}

/// A fresh buffer holding `bytes`.
///
/// # Safety
/// Same contract as [`alloc_string`].
unsafe fn copy_into_fresh(bytes: &[u8]) -> Result<*const c_char, BufferRefusal> {
    let data = alloc_string_uninit(bytes.len())?;
    ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
    Ok(data as *const c_char)
}

/// Allocate a string buffer of exactly `len` payload bytes and return a
/// pointer to its (uninitialised) payload, with the length header and the
/// trailing NUL already written. The caller MUST fill all `len` bytes
/// before the string is observed. The single owner of the
/// `[ i64 len | bytes | NUL ]` layout — both [`copy_into_fresh`] (from a slice)
/// and [`AxleString::build`] (fill in place) go through it.
///
/// # Safety
/// Same contract as [`alloc_string`]: the result is freed exactly once via
/// [`axle_string_free`]; the `len` payload bytes are written before any read.
unsafe fn alloc_string_uninit(len: usize) -> Result<*mut u8, BufferRefusal> {
    // Reject a `len` whose header + NUL would overflow `usize` before it wraps
    // to a tiny malloc the NUL write then overruns. The bound lives in
    // `axle_common::limits` because codegen's inlined clone fast path shares it.
    if len as u64 > limits::STRING_MAX_PAYLOAD_BYTES {
        return Err(BufferRefusal::TooLong);
    }
    // `HEADER + len + 1`, spelled once in `axle_common::limits`: this total is
    // the recycler's size class, and a site that computes it a byte differently
    // keys a different class for exactly the lengths that straddle a boundary.
    let total = len + limits::STRING_ALLOC_OVERHEAD_BYTES as usize;
    // The thread-local recycler, not `libc::malloc`: this is the string
    // layout's only allocation site and `axle_string_free` its only release,
    // so both ends key the same size class.
    let base = string_cache::axle_string_pool_alloc(total);
    if base.is_null() {
        return Err(BufferRefusal::OutOfMemory);
    }
    // Native-endian `i64` length header — read back as a plain `i64` load
    // at `ptr - 8` by codegen and by [`AxleString::len`].
    *(base as *mut i64) = len as i64;
    let data = base.add(HEADER);
    *data.add(len) = 0;
    Ok(data)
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

    /// Build an owned string from a Rust `String`; ownership transfers to the
    /// runtime, which frees it with [`axle_string_free`] (never `libc::free` on
    /// the data pointer, which misses the header).
    ///
    /// An interior NUL would silently truncate the C-string view, so it raises
    /// `IllegalArgumentException` and answers the null sentinel.
    pub fn from_rust(s: String) -> Self {
        if s.contains('\0') {
            raise(exception_name::ILLEGAL_ARGUMENT, INTERIOR_NUL_MESSAGE);
            // Null directly, as in `build`: `empty()` allocates.
            return Self { ptr: ptr::null() };
        }
        // SAFETY: `alloc_string` mallocs the header + bytes + NUL and hands
        // ownership to the caller (freed via `axle_string_free`).
        Self {
            ptr: unsafe { alloc_string(s.as_bytes()) },
        }
    }

    /// Build an owned string from bytes the caller guarantees are UTF-8, in one
    /// allocation with no intermediate `String`. An interior NUL is rejected as
    /// in [`from_rust`].
    pub fn from_bytes(bytes: &[u8]) -> Self {
        if bytes.contains(&0) {
            raise(exception_name::ILLEGAL_ARGUMENT, INTERIOR_NUL_MESSAGE);
            return Self { ptr: ptr::null() };
        }
        // SAFETY: `alloc_string` writes the header + bytes + NUL in one
        // allocation; ownership transfers to the caller.
        Self {
            ptr: unsafe { alloc_string(bytes) },
        }
    }

    /// Build an owned string of exactly `len` bytes filled in place by `fill`:
    /// one allocation, no scratch buffer, no validation, no NUL scan. `fill`
    /// must write all `len` bytes, and the caller guarantees they are valid,
    /// NUL-free UTF-8.
    pub fn build(len: usize, fill: impl FnOnce(&mut [u8])) -> Self {
        if len == 0 {
            return Self::empty();
        }
        // SAFETY: `alloc_string_uninit` reserves header + len + NUL; `fill`
        // writes exactly `len` bytes into the payload slice before the
        // string is observed, and ownership of the buffer transfers here.
        unsafe {
            let data = match alloc_string_uninit(len) {
                Ok(data) => data,
                Err(refusal) => {
                    return Self {
                        ptr: refusal.raise(),
                    }
                }
            };
            fill(slice::from_raw_parts_mut(data, len));
            Self {
                ptr: data as *const c_char,
            }
        }
    }

    /// The string's pointer as an `i64` — the widened `Future<string>` payload
    /// an IO wait resolves to. Ownership transfers to the awaiting side.
    pub fn into_raw_i64(self) -> i64 {
        self.ptr as i64
    }

    /// Borrowed UTF-8 view of the payload: `""` on a null pointer, and the valid
    /// prefix on ill-formed bytes — corruption truncates the view, it does not
    /// erase it.
    pub fn as_str(&self) -> &str {
        if self.ptr.is_null() {
            return "";
        }
        let len = self.len();
        // SAFETY: header invariant — `len` bytes follow `ptr` (built by
        // `alloc_string`). UTF-8 validity is checked below, not assumed.
        let bytes = unsafe { slice::from_raw_parts(self.ptr as *const u8, len) };
        match str::from_utf8(bytes) {
            Ok(s) => s,
            Err(e) => {
                let valid = e.valid_up_to();
                // SAFETY: `bytes[..valid]` is valid UTF-8 by the contract
                // of `Utf8Error::valid_up_to`.
                unsafe { str::from_utf8_unchecked(&bytes[..valid]) }
            }
        }
    }

    /// Borrowed raw payload bytes, O(1) and **unvalidated** (unlike [`as_str`],
    /// which scans the payload) — for consumers that move bytes verbatim, such
    /// as a socket write.
    pub fn as_bytes(&self) -> &[u8] {
        if self.ptr.is_null() {
            return &[];
        }
        let len = self.len();
        // SAFETY: header invariant — `len` bytes follow `ptr` (built by
        // `alloc_string` / `build`); the borrow is tied to `&self`.
        unsafe { slice::from_raw_parts(self.ptr as *const u8, len) }
    }

    /// Byte length (not codepoint count): a header load through
    /// [`string_len::axle_string_byte_len`], the same body the native-IR leaf
    /// inlines, so the null guard, tag mask and clamp live once.
    pub fn len(&self) -> usize {
        string_len::axle_string_byte_len(self.ptr) as usize
    }

    /// Whether the payload has no bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Zero-sized exception payload stub (ABI rationale in the module header).
///
/// Every factory on this type is a *throw*: it routes through [`raise`], which
/// writes the diagnostic, arms the thread's exception slot so the post-call
/// check fires the catch dispatch, and in debug builds records the pair for
/// [`AxleException::last_raised`]. The returned value carries nothing; the side
/// effect is the raise.
#[repr(C)]
#[derive(Default)]
pub struct AxleException;

#[cfg(test)]
mod tests {
    use std::mem;

    use super::*;
    use crate::exception::take_pending_exception_pair;

    #[test]
    fn axle_string_roundtrips_through_from_rust() {
        let s = AxleString::from_rust("hello".to_string());
        assert_eq!(s.as_str(), "hello");
        assert_eq!(s.len(), 5);
        assert!(!s.is_empty());
    }

    #[test]
    fn axle_string_empty_is_safe() {
        let s = AxleString { ptr: ptr::null() };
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

    /// A length no allocation can hold is named as such, before anything is asked of
    /// the allocator, and the null sentinel comes back beside the raise.
    #[test]
    fn test_build_past_the_payload_bound_raises_the_length_not_the_memory() {
        let too_long = limits::STRING_MAX_PAYLOAD_BYTES as usize + 1;
        let refused = AxleString::build(too_long, |_| unreachable!("nothing to fill"));
        assert!(refused.ptr.is_null());
        // SAFETY: takes this thread's own exception slot.
        let raised = unsafe { take_pending_exception_pair() };
        let (_, message) = raised.expect("the refusal is raised");
        assert_eq!(message, BufferRefusal::TooLong.message());
        assert_ne!(message, BufferRefusal::OutOfMemory.message());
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
        assert_eq!(axle_string_byte_len(ptr::null()), 0);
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
        assert_eq!(axle_string_byte_at(ptr::null(), 0), -1);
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
        assert_eq!(axle_string_char_count_prefix(ptr::null(), 6), 0);
        // SAFETY: `s.ptr` came from `alloc_string` via `from_rust`.
        unsafe { axle_string_free(s.ptr) };
    }

    #[test]
    fn axle_string_is_one_pointer_wide() {
        // ABI invariant. If this breaks, every native FFI call
        // returning a string segfaults on Windows x64.
        assert_eq!(
            mem::size_of::<AxleString>(),
            mem::size_of::<*const c_char>()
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
        assert_eq!(mem::size_of::<AxleException>(), 0);
    }
}

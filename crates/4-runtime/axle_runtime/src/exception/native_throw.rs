//! Native-FFI throw bridge + the `ExceptionPayload` placeholder.
//!
//! Entry: `#[axle_native]` Rust code calls `axle_native_throw(class, msg)`
//! (its C-ABI callers, including codegen-emitted `throw` sites, hand over
//! NUL-terminated pointers) or [`throw_native_str`] (same-crate callers
//! that already own `(class, message)` as `&str`, e.g.
//! [`crate::marshal::raise`] — no CString round trip). Exit: both funnel
//! through [`resolve_class_id`] (name → id via [`super::registry`]) and
//! [`stash_native_throw`], which materialises the message into the
//! recycled [`MESSAGE_BUF`], populates the thread-local placeholder so the
//! `catch e : X` binding lands on a non-null pointer with a real
//! `message`, and stashes the pair via [`super::slot::__axle_throw`].
//! Codegen's post-call poll then dispatches normally.

use std::cell::{RefCell, UnsafeCell};
use std::ffi::CStr;
use std::os::raw::c_char;
use std::ptr;

use axle_common::abi::{EXCEPTION_MESSAGE_FIELD_INDEX, NO_CLASS_ID};

use crate::diag::diag_eprint;

use super::registry;
use super::slot::__axle_throw;
use super::verbose;

/// Resolve `class_name` to a registered class id, emitting the
/// "unregistered exception class" stderr diagnostic on a miss so the
/// developer sees the registration gap (dispatch then skips every user
/// `catch` and unwinds into `axle_unhandled_exception`). Shared by
/// [`axle_native_throw`] (name arrives as a NUL-terminated C string) and
/// [`throw_native_str`] (name arrives as an already-owned `&str`).
fn resolve_class_id(class_name: &str) -> u32 {
    registry::id_for_name(class_name).unwrap_or_else(|| {
        let short = class_name.rsplit_once("::").map_or(class_name, |(_, s)| s);
        diag_eprint(format_args!(
            "axle: native throw of unregistered exception class `{}` — \
             ensure axle_register_exception_class was called for it",
            short
        ));
        NO_CLASS_ID
    })
}

/// Stash `message` as this thread's pending native exception under
/// `class_id` — the single point [`axle_native_throw`],
/// [`throw_native_str`] and [`restash_native`] all route through.
///
/// Thread-local Exception placeholder.
///
/// Layout matches `lang.axle`'s `Exception` class:
///   { ptr message, i32 __type_id }
/// exactly as codegen lays it out (see `decl_types.rs`). Field reads
/// from `e.message` / `e.__type_id` GEP into the same offsets they'd
/// use on a heap-allocated instance, so user `catch e : X` blocks see
/// real data instead of a zeroed sentinel.
///
/// *Per-thread static* rather than `libc::malloc` per throw: the
/// polling model keeps at most one exception in flight per thread
/// between throw and catch, so one cell suffices — and it can never
/// produce a null `e`. The `message` pointer lives in a parallel
/// thread-local length-prefixed buffer, recycled in place (when it
/// already has room) or reallocated on the next throw, so its bytes
/// stay valid for the whole throw→catch window in well-formed code.
///
/// TRIPWIRE: any future Exception subclass that carries an
/// `ArenaRef<T>` field will dangle past this point. The arena reset of
/// the throwing function fires before any catch block reads the
/// exception, so an arena pointer in the payload would point at freed
/// bump space. Either heap-promote arena fields at throw time, or
/// reject the layout in sema before this placeholder carries one.
///
/// `message` is materialised as a real length-prefixed Axle string (same
/// `[ i64 len | bytes | NUL ]` layout every string carries), so a
/// `catch e : X { … e.message … }` reads a valid `string` with an O(1)
/// length. [`MsgBuf::fill`] reuses the thread-local buffer in place when
/// its capacity already covers `message`, so a throw/catch loop that
/// keeps re-throwing a similarly-sized message allocates once instead of
/// once per throw. On OOM during a growth allocation the placeholder
/// message becomes null, and the catch-side `e.message` reads back as
/// the empty string — no crash.
///
/// # Safety
/// Touches this thread's placeholder and message buffer; no outstanding
/// `&`/`&mut` reference to either may exist across the call (the only
/// readers are the LLVM-emitted field GEPs after the throw returns).
unsafe fn stash_native_throw(class_id: u32, message: &[u8]) {
    let msg_ptr = MESSAGE_BUF.with(|cell| cell.borrow_mut().fill(message));
    let placeholder = PLACEHOLDER.with(|cell| {
        // SAFETY: thread-local, single-threaded mutation; no outstanding
        // `&` reference because the only readers are the LLVM-emitted
        // field GEPs after the throw returns.
        let p = &mut *cell.get();
        p.message = msg_ptr;
        p.type_id = class_id as i32;
        cell.get() as *mut u8
    });
    __axle_throw(placeholder, class_id);
}

/// Throw an exception of class `class_name` from native FFI code.
///
/// `message` is written into the placeholder's `message` slot — the same
/// offset a `catch e : X` block's `e.message` GEP reads, since every
/// exception inherits `message` from `Exception`. When the class is
/// unknown to the registry the throw uses `NO_CLASS_ID`, so the dispatch
/// chain skips every user `catch` and the program terminates via
/// `axle_unhandled_exception`, surfacing the stderr message.
///
/// # Safety
/// Both pointers must be NUL-terminated UTF-8 or `null`.
#[no_mangle]
pub unsafe extern "C" fn axle_native_throw(
    class_name_ptr: *const c_char,
    message_ptr: *const c_char,
) {
    let class_id = if class_name_ptr.is_null() {
        NO_CLASS_ID
    } else {
        match CStr::from_ptr(class_name_ptr).to_str() {
            Ok(name) => resolve_class_id(name),
            Err(_) => NO_CLASS_ID,
        }
    };
    // Mirror the diagnostic on stderr only under AXLE_VERBOSE. A caught
    // throw stays silent; the unhandled path still
    // prints unconditionally, so a genuinely-uncaught exception always
    // surfaces.
    if verbose::enabled() {
        let class = if class_name_ptr.is_null() {
            "<unknown>"
        } else {
            CStr::from_ptr(class_name_ptr).to_str().unwrap_or("<utf8?>")
        };
        let msg = if message_ptr.is_null() {
            ""
        } else {
            CStr::from_ptr(message_ptr).to_str().unwrap_or("")
        };
        diag_eprint(format_args!("axle: [{}] {}", class, msg));
    }
    let msg_bytes: &[u8] = if message_ptr.is_null() {
        &[]
    } else {
        CStr::from_ptr(message_ptr).to_bytes()
    };
    stash_native_throw(class_id, msg_bytes);
}

/// Throw path for callers that already own `(class, message)` as Rust
/// `&str`s — used by [`crate::marshal::raise`], the `#[axle_native]` shim
/// bridge. Skips the CString round trip [`axle_native_throw`] needs for
/// its C-ABI callers (codegen-emitted throws, whose class/message
/// pointers already are NUL-terminated C strings): the class id resolves
/// straight off the borrowed `&str`, and the message bytes go directly
/// into [`stash_native_throw`] with no intermediate allocation or
/// NUL-terminator scan.
///
/// # Safety
/// Same contract as [`axle_native_throw`]: touches only this thread's
/// exception slot, placeholder and message buffer.
pub(crate) unsafe fn throw_native_str(class_name: &str, message: &str) {
    let class_id = resolve_class_id(class_name);
    if verbose::enabled() {
        diag_eprint(format_args!("axle: [{}] {}", class_name, message));
    }
    stash_native_throw(class_id, message.as_bytes());
}

/// LLVM-compatible layout of the runtime's `Exception` class
/// (`runtime/lang.axle`). Codegen's `decl_types.rs` builds the user
/// struct as `{ ptr message, i32 __type_id }` under standard C
/// alignment; matching field order + `#[repr(C)]` makes the placeholder
/// bytes interchangeable with a heap-allocated instance from the
/// perspective of field-read GEPs.
#[repr(C)]
struct ExceptionPayload {
    message: *const c_char,
    type_id: i32,
}

// Build-time tripwires for the Rust side of the layout. Catches a future
// reorder/repack of `ExceptionPayload` instantly (fails to compile rather
// than corrupting `e.message` reads at runtime). The matching cross-crate
// tripwire — drift in `runtime/lang.axle`'s `Exception` declaration vs
// codegen's struct layout — lives as a comment above that source class
// because Rust can't see Axle source at const-eval time.
//
// Asserts are LP64-only — Axle's LLVM codegen lays out `Exception` as
// `{ ptr, i32 }` under standard C alignment, giving offsets {0, 8} on
// 64-bit. The compiler hard-requires a 64-bit host (LLVM 18 + lld + LP64
// runtime); rather than silently letting a 32-bit cross-compile emit a
// struct that doesn't match this Rust layout, surface a compile error.
#[cfg(not(target_pointer_width = "64"))]
compile_error!("axle_runtime requires a 64-bit (LP64) target");

// `message` is field `EXCEPTION_MESSAGE_FIELD_INDEX` (0) — the single
// source codegen's native-throw load also ties to. A reorder that moved
// it would fail this assert here and the matching one in codegen.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(EXCEPTION_MESSAGE_FIELD_INDEX == 0);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::offset_of!(ExceptionPayload, message) == 0);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::offset_of!(ExceptionPayload, type_id) == 8);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ExceptionPayload>() == 16);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::align_of::<ExceptionPayload>() == 8);

// `type_id` is `i32` but `NO_CLASS_ID` is `u32`. The placeholder seeds
// `type_id` with `NO_CLASS_ID as i32` and the dispatch reads the slot
// back as `u32`; pin the round-trip so a future `NO_CLASS_ID` value that
// didn't survive `u32 -> i32 -> u32` (e.g. a positive id > i32::MAX)
// fails to compile rather than aliasing a real class id.
const _: () = assert!(NO_CLASS_ID as i32 as u32 == NO_CLASS_ID);

thread_local! {
    /// Per-thread placeholder for native-thrown exceptions. See the long
    /// comment in `axle_native_throw` for the layout rationale.
    static PLACEHOLDER: UnsafeCell<ExceptionPayload> = const {
        UnsafeCell::new(ExceptionPayload {
            message: ptr::null(),
            type_id: NO_CLASS_ID as i32, // -1; always overwritten before use
        })
    };

    /// Owned message buffer paired with the placeholder. [`MsgBuf::fill`]
    /// recycles the allocation in place across throws whose message fits
    /// the existing capacity; the thread-local's own drop frees the last
    /// buffer at thread exit, so at most one heap-allocated message lives
    /// per thread and none leaks.
    ///
    /// No `Drop` on [`MsgBuf`], deliberately: a thread-local whose value
    /// must be dropped makes the compiler emit a TLS teardown callback the
    /// linker keeps as a root, and that root costs every binary its floor
    /// (see [`crate::lazy_slot`]). [`teardown`] releases the buffer at the
    /// end of the thread body instead. The struct is two words, so it
    /// stays in the slot rather than behind a pointer — the throw path
    /// pays no indirection for this.
    static MESSAGE_BUF: RefCell<MsgBuf> = const { RefCell::new(MsgBuf::EMPTY) };
}

/// Owns one length-prefixed exception-message buffer (`[ i64 len | bytes |
/// NUL ]`, pointer at the bytes), recycled in place across throws whose
/// message fits the buffer's existing payload capacity — a tight
/// throw/catch loop that keeps re-throwing a similarly-sized message
/// allocates once instead of once per throw. Returns the buffer to the
/// string-buffer recycler at its base — `STRING_HEADER` bytes before the
/// data pointer — on growth and on thread exit.
///
/// The raw pointer makes `MsgBuf` `!Send` / `!Sync`, which is intentional:
/// it lives only inside the `MESSAGE_BUF` thread-local and must never cross
/// a thread boundary (each thread owns its own buffer).
struct MsgBuf {
    /// Data pointer (first payload byte), or null when unallocated.
    ptr: *mut u8,
    /// Payload capacity in bytes — the length the buffer was originally
    /// allocated for. The physical allocation reserves `cap + 1` bytes
    /// after the header (payload + trailing NUL), so any message with
    /// `len <= cap` is written in place without a fresh `malloc`.
    cap: usize,
}

impl MsgBuf {
    /// The empty, unallocated buffer — the `MESSAGE_BUF` initial state.
    const EMPTY: Self = Self {
        ptr: ptr::null_mut(),
        cap: 0,
    };

    /// Write `message` into this buffer (length header, payload, trailing
    /// NUL), reusing the existing allocation in place when
    /// `message.len() <= self.cap`; otherwise frees it and allocates a
    /// fresh buffer sized exactly to `message.len()`. Returns the data
    /// pointer to hand to the exception placeholder, or null on OOM
    /// during a growth allocation (the placeholder message then reads
    /// back as the empty string — see [`stash_native_throw`]).
    fn fill(&mut self, message: &[u8]) -> *const c_char {
        if self.ptr.is_null() || message.len() > self.cap {
            self.release();
            // SAFETY: `alloc_string_raw` mallocs header + len + NUL and
            // hands ownership to the caller; `self` becomes that owner.
            let fresh = unsafe { crate::marshal::alloc_string_raw(message) };
            if fresh.is_null() {
                return ptr::null();
            }
            self.ptr = fresh as *mut u8;
            self.cap = message.len();
            return fresh;
        }
        // SAFETY: `self.ptr` is a live `alloc_string_raw`-shaped buffer
        // whose physical payload room is `self.cap + 1` bytes; the guard
        // above established `message.len() <= self.cap`, so the header
        // write, the copy, and the trailing NUL all stay inside it.
        unsafe {
            *(self.ptr.sub(STRING_HEADER) as *mut i64) = message.len() as i64;
            std::ptr::copy_nonoverlapping(message.as_ptr(), self.ptr, message.len());
            *self.ptr.add(message.len()) = 0;
        }
        self.ptr as *const c_char
    }

    /// Free the current allocation, if any, and reset to the empty state.
    ///
    /// Back to the string-buffer recycler, not to `libc::free`. This buffer
    /// came from `alloc_string_raw`, which takes it from
    /// `axle_string_pool_alloc` — so the two ends must key the same size
    /// class, and the release must reach the same allocator the block was
    /// taken from.
    ///
    /// The size is keyed on `self.cap`, **not** on the length header: `cap` is
    /// the payload the buffer was *allocated* for and a reuse in place never
    /// raises it, so a shorter message leaves a header that understates the
    /// block. Keying on that header would return a large block to a small
    /// class and hand the next caller a `dealloc` layout the allocation never
    /// used.
    fn release(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` is a data pointer from `alloc_string_raw`;
            // the allocation starts `STRING_HEADER` bytes before it and spans
            // `cap + STRING_ALLOC_OVERHEAD` — verbatim the total the
            // allocation asked the pool for.
            //
            // This runs from `teardown`, whose position in the thread's
            // shutdown `thread_teardown::run` fixes — so the recycler this
            // hands the block back to is still there. The pool's entry point
            // reaches its cache through `try_with` and falls back to the
            // global allocator anyway, which releases at the same class
            // layout because both sides round through one `class_bytes`.
            unsafe {
                crate::string_cache::axle_string_pool_free(
                    self.ptr.sub(STRING_HEADER),
                    self.cap + STRING_ALLOC_OVERHEAD,
                )
            };
            self.ptr = ptr::null_mut();
            self.cap = 0;
        }
    }
}

/// Return this thread's recycled message buffer to the string pool.
///
/// Called by [`crate::thread_teardown::run`] — the explicit stand-in for
/// the `Drop` [`MsgBuf`] deliberately does not have. A thread that never
/// raised has an empty buffer and this is a no-op.
pub(crate) fn teardown() {
    MESSAGE_BUF.with(|cell| cell.borrow_mut().release());
}

/// Byte size of the string length header (`marshal::alloc_string_raw`).
const STRING_HEADER: usize = axle_common::limits::STRING_HEADER_SIZE as usize;

/// What a buffer costs beyond its payload — the header and the trailing NUL.
/// The total this buffer is released for, and therefore the recycler size class
/// it is returned to, so it is read from the shared table rather than added up
/// here (see [`axle_common::limits::STRING_ALLOC_OVERHEAD_BYTES`]).
const STRING_ALLOC_OVERHEAD: usize = axle_common::limits::STRING_ALLOC_OVERHEAD_BYTES as usize;

/// Stash a `TimeoutException` in this thread's exception slot. The
/// expiry edge of `Future.timeout(ms)` calls it after cancelling the
/// unfinished future; the codegen post-call poll that follows routes
/// the throw into an enclosing `catch` or propagates it out of the
/// machine. Timeout is the async world's single error channel —
/// caught by the same `try`/`catch` as any other async throw.
///
/// # Safety
///
/// No preconditions; touches only this thread's exception slot via the
/// `marshal::raise` → [`axle_native_throw`] bridge.
#[no_mangle]
pub unsafe extern "C" fn axle_raise_timeout() {
    crate::marshal::raise(
        axle_common::lang::exception_name::TIMEOUT,
        "operation timed out",
    );
}

/// Address of this thread's native-throw placeholder cell. A stashed
/// exception pointer equal to this aliases the single per-thread cell —
/// the polling model assumed at most one in-flight throw, but the
/// coroutine scheduler can settle several throwing machines in one pass,
/// so such a pointer must be snapshotted before the next native throw
/// overwrites the cell.
pub(crate) fn placeholder_addr() -> *const u8 {
    PLACEHOLDER.with(|cell| cell.get() as *const u8)
}

/// If the pending exception is this thread's native placeholder, copy its
/// message bytes into an owned buffer so the capture survives a later
/// native throw on the same thread. Returns `None` for a user heap
/// exception object — its pointer is independently owned and needs no
/// snapshot.
///
/// # Safety
/// Reads this thread's exception slot + placeholder; call **before**
/// [`super::slot::axle_take_exception`] clears the slot.
pub(crate) unsafe fn snapshot_if_native() -> Option<Vec<u8>> {
    let cur = super::slot::current_exception_ptr() as *const u8;
    if !std::ptr::eq(cur, placeholder_addr()) {
        return None;
    }
    let msg = PLACEHOLDER.with(|cell| (*cell.get()).message);
    if msg.is_null() {
        Some(Vec::new())
    } else {
        // The placeholder message is always NUL-terminated (written by
        // `alloc_string_raw`), and exception messages carry no interior
        // NUL, so the C-string view recovers the exact bytes.
        Some(CStr::from_ptr(msg).to_bytes().to_vec())
    }
}

/// Re-stash a previously-snapshotted native exception: rebuild the
/// message buffer + placeholder from the owned bytes (recycling the
/// existing buffer in place when it has room), then stash with the
/// already-known class id (no name→id lookup). Used by the awaiter when it
/// consumes a coroutine that threw a native exception, so the catch reads
/// the message that machine threw — not whatever later overwrote the cell.
///
/// # Safety
/// Touches this thread's exception slot, placeholder and message buffer.
pub(crate) unsafe fn restash_native(bytes: &[u8], class_id: u32) {
    stash_native_throw(class_id, bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exception::slot;

    /// `axle_native_throw` writes the message into the placeholder at the
    /// same offsets codegen's field-read GEPs use, so `e.message` /
    /// `e.__type_id` from a catch block see the populated values.
    #[test]
    fn native_throw_populates_message_and_type_id() {
        unsafe {
            slot::reset();
            super::registry::axle_register_exception_class(c"NativeThrowProbe".as_ptr(), 314);
            axle_native_throw(c"NativeThrowProbe".as_ptr(), c"the message".as_ptr());
            let p = slot::current_exception_ptr() as *const ExceptionPayload;
            assert!(!p.is_null());
            assert_eq!((*p).type_id, 314);
            let msg = CStr::from_ptr((*p).message).to_str().unwrap();
            assert_eq!(msg, "the message");
            slot::axle_take_exception();
        }
    }

    /// The growth path, which is the one that *releases* a buffer before
    /// taking a new one — and so the one where a mismatched deallocator
    /// bites. The buffer comes from the string-buffer recycler
    /// (`alloc_string_raw` → `axle_string_pool_alloc`) and must go back to
    /// it: on Windows the recycler's blocks come from `HeapAlloc` while
    /// `libc::free` works the CRT heap, and handing one to the other
    /// corrupts silently rather than failing.
    ///
    /// Grow, shrink (reused in place, no release), then grow again — so the
    /// release runs twice with two different totals, and the second
    /// allocation reuses whatever the first release left in the pool.
    #[test]
    fn native_throw_message_growth_round_trips_through_the_pool() {
        unsafe {
            slot::reset();
            super::registry::axle_register_exception_class(c"NativeThrowGrowth".as_ptr(), 91);
            for message in [
                c"tiny".as_ptr(),
                c"a considerably longer message than the first".as_ptr(),
                c"short".as_ptr(),
                c"longer again, past the capacity the first growth reserved".as_ptr(),
            ] {
                axle_native_throw(c"NativeThrowGrowth".as_ptr(), message);
                let p = slot::current_exception_ptr() as *const ExceptionPayload;
                assert!(!p.is_null());
                assert_eq!(
                    CStr::from_ptr((*p).message).to_bytes(),
                    CStr::from_ptr(message).to_bytes(),
                    "the recycled buffer must hold the message just written"
                );
                slot::axle_take_exception();
            }
        }
    }

    /// A second native throw replaces the first message in the
    /// thread-local buffer (recycled in place — no per-throw leak).
    /// Reading the placeholder after the second throw yields the second
    /// message.
    #[test]
    fn native_throw_second_time_overwrites_message() {
        unsafe {
            slot::reset();
            super::registry::axle_register_exception_class(c"NativeThrowProbe2".as_ptr(), 271);
            axle_native_throw(c"NativeThrowProbe2".as_ptr(), c"first".as_ptr());
            slot::axle_take_exception();
            axle_native_throw(c"NativeThrowProbe2".as_ptr(), c"second".as_ptr());
            let p = slot::current_exception_ptr() as *const ExceptionPayload;
            let msg = CStr::from_ptr((*p).message).to_str().unwrap();
            assert_eq!(msg, "second");
            slot::axle_take_exception();
        }
    }

    /// A second throw whose message fits the first message's allocated
    /// capacity reuses the same `MESSAGE_BUF` allocation in place (same
    /// data pointer) instead of freeing and re-`malloc`ing — the
    /// recycling `MsgBuf::fill` exists for. The delivered message is
    /// still byte-exact after the swap.
    #[test]
    fn native_throw_recycles_message_buffer_in_place_when_it_fits() {
        unsafe {
            slot::reset();
            super::registry::axle_register_exception_class(c"NativeThrowProbe3".as_ptr(), 555);

            axle_native_throw(c"NativeThrowProbe3".as_ptr(), c"first message".as_ptr());
            let p = slot::current_exception_ptr() as *const ExceptionPayload;
            let first_ptr = (*p).message;
            assert_eq!(CStr::from_ptr(first_ptr).to_str().unwrap(), "first message");
            slot::axle_take_exception();

            // Shorter message: fits within the capacity the first throw
            // allocated, so the buffer is recycled — same data pointer.
            axle_native_throw(c"NativeThrowProbe3".as_ptr(), c"short".as_ptr());
            let p2 = slot::current_exception_ptr() as *const ExceptionPayload;
            let second_ptr = (*p2).message;
            assert_eq!(
                second_ptr, first_ptr,
                "message fits the existing capacity — buffer must be reused in place"
            );
            assert_eq!(CStr::from_ptr(second_ptr).to_str().unwrap(), "short");
            slot::axle_take_exception();
        }
    }

    /// `crate::marshal::raise` (the `#[axle_native]` shim bridge) delivers
    /// a NUL-free message byte-exact — it hands the message straight from
    /// the caller's `&str` into the recycled `MESSAGE_BUF` via
    /// `throw_native_str`, no `CString` round trip.
    #[test]
    fn raise_delivers_exact_message_with_no_interior_nul() {
        unsafe {
            slot::reset();
            super::registry::axle_register_exception_class(c"RaisePlainProbe".as_ptr(), 778);
            crate::marshal::raise("RaisePlainProbe", "plain message");
            let p = slot::current_exception_ptr() as *const ExceptionPayload;
            assert_eq!(
                CStr::from_ptr((*p).message).to_str().unwrap(),
                "plain message"
            );
            slot::axle_take_exception();
        }
    }

    /// `crate::marshal::raise` truncates a message containing an interior
    /// NUL at the first NUL byte and appends an ellipsis — the same
    /// fallback a NUL-terminated C string boundary applies —
    /// preserving `snapshot_if_native`'s "no interior NUL" invariant even
    /// though `raise` no longer routes the message through a `CString`.
    #[test]
    fn raise_truncates_message_with_interior_nul() {
        unsafe {
            slot::reset();
            super::registry::axle_register_exception_class(c"RaiseNulProbe".as_ptr(), 779);
            crate::marshal::raise("RaiseNulProbe", "abc\0def");
            let p = slot::current_exception_ptr() as *const ExceptionPayload;
            assert_eq!(CStr::from_ptr((*p).message).to_str().unwrap(), "abc…");
            slot::axle_take_exception();
        }
    }

    /// A snapshot taken at capture time survives a *second* native throw on
    /// the same thread (which overwrites the placeholder and frees the first
    /// message buffer). Re-stashing the snapshot reproduces the original
    /// message and class — the property the coroutine scheduler relies on
    /// when two throwing machines settle in one pass.
    #[test]
    fn snapshot_survives_second_native_throw_and_restashes() {
        unsafe {
            slot::reset();
            super::registry::axle_register_exception_class(c"ProbeA".as_ptr(), 100);
            super::registry::axle_register_exception_class(c"ProbeB".as_ptr(), 200);

            // Machine A throws; the scheduler snapshots before the next throw.
            axle_native_throw(c"ProbeA".as_ptr(), c"message A".as_ptr());
            let class_a = slot::current_class_id();
            let snap_a = snapshot_if_native().expect("A is a native throw");
            slot::axle_take_exception();
            assert_eq!(&snap_a, b"message A");

            // Machine B throws — overwrites the placeholder, frees A's buffer.
            axle_native_throw(c"ProbeB".as_ptr(), c"message B".as_ptr());
            let snap_b = snapshot_if_native().expect("B is a native throw");
            slot::axle_take_exception();
            assert_eq!(&snap_b, b"message B");

            // A's awaiter re-stashes from the owned snapshot: it must read A.
            restash_native(&snap_a, class_a);
            let p = slot::current_exception_ptr() as *const ExceptionPayload;
            assert_eq!(CStr::from_ptr((*p).message).to_str().unwrap(), "message A");
            assert_eq!((*p).type_id as u32, 100);
            slot::axle_take_exception();
        }
    }

    /// A user heap exception (pointer ≠ placeholder) is not snapshotted —
    /// its object is independently owned, so `snapshot_if_native` returns
    /// `None` and the stash carries the raw pointer.
    #[test]
    fn heap_exception_is_not_snapshotted() {
        unsafe {
            slot::reset();
            __axle_throw(0xcafe as *mut u8, 7);
            assert!(snapshot_if_native().is_none());
            slot::axle_take_exception();
        }
    }
}

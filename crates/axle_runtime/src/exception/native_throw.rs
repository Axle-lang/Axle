//! Native-FFI throw bridge + the `ExceptionPayload` placeholder.
//!
//! Entry: `#[axle_native]` Rust code calls `axle_native_throw(class, msg)`.
//! Exit: the class id is resolved by name through [`super::registry`], a
//! thread-local placeholder is populated so the `catch e : X` binding
//! lands on a non-null pointer with a real `message`, and the pair is
//! stashed via [`super::slot::__axle_throw`]. Codegen's post-call poll
//! then dispatches normally.

use std::cell::{RefCell, UnsafeCell};
use std::ffi::CStr;
use std::fmt;
use std::io::Write;
use std::os::raw::c_char;
use std::ptr;

use std::sync::OnceLock;

use axle_common::abi::{EXCEPTION_MESSAGE_FIELD_INDEX, NO_CLASS_ID};

use super::registry;
use super::slot::__axle_throw;

/// `true` when `AXLE_VERBOSE` is set. Cached on first throw so the
/// per-throw path is a single atomic load, not a process-wide
/// environment-lock acquisition.
fn verbose_enabled() -> bool {
    static VERBOSE: OnceLock<bool> = OnceLock::new();
    *VERBOSE.get_or_init(|| std::env::var_os("AXLE_VERBOSE").is_some())
}

/// Best-effort stderr diagnostic that never unwinds.
///
/// `eprintln!` panics (`"failed printing to stderr"`) when the write to
/// stderr fails. On the runtime's `extern "C"` entries — a native throw, a
/// terminal abort, an OOM frame allocation — that unwind would cross the
/// C-ABI boundary, which is UB (CONV-023). Routing every runtime diagnostic
/// on those paths through here degrades a broken stderr to silence instead
/// of a crash: the write result is discarded, so no error can propagate.
pub(crate) fn diag_eprint(args: fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr(), "{}", args);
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
            Ok(name) => registry::id_for_name(name).unwrap_or_else(|| {
                // Registry miss: dispatch will skip every user `catch` and
                // unwind into `axle_unhandled_exception`. Name the
                // mismatch so the developer sees the registration gap.
                let short = name.rsplit_once("::").map_or(name, |(_, s)| s);
                diag_eprint(format_args!(
                    "axle: native throw of unregistered exception class `{}` — \
                     ensure axle_register_exception_class was called for it",
                    short
                ));
                NO_CLASS_ID
            }),
            Err(_) => NO_CLASS_ID,
        }
    };
    // Mirror the diagnostic on stderr only under AXLE_VERBOSE. A caught
    // throw stays silent; the unhandled path still
    // prints unconditionally, so a genuinely-uncaught exception always
    // surfaces.
    if verbose_enabled() {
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
    // Thread-local Exception placeholder.
    //
    // Layout matches `lang.axle`'s `Exception` class:
    //   { ptr message, i32 __type_id }
    // exactly as codegen lays it out (see `decl_types.rs`). Field reads
    // from `e.message` / `e.__type_id` GEP into the same offsets they'd
    // use on a heap-allocated instance, so user `catch e : X` blocks see
    // real data instead of a zeroed sentinel.
    //
    // *Per-thread static* rather than `libc::malloc` per throw: the
    // polling model keeps at most one exception in flight per thread
    // between throw and catch, so one cell suffices — and it can never
    // produce a null `e`. The `message` pointer lives in a parallel
    // thread-local length-prefixed buffer, freed and replaced on the next
    // throw, so its bytes stay valid for the whole throw→catch window in
    // well-formed code.
    //
    // TRIPWIRE: any future Exception subclass that carries an
    // `ArenaRef<T>` field will dangle past this point. The arena reset of
    // the throwing function fires before any catch block reads the
    // exception, so an arena pointer in the payload would point at freed
    // bump space. Either heap-promote arena fields at throw time, or
    // reject the layout in sema before this placeholder carries one.
    let msg_bytes: &[u8] = if message_ptr.is_null() {
        &[]
    } else {
        CStr::from_ptr(message_ptr).to_bytes()
    };
    // Materialise the message as a real length-prefixed Axle string (same
    // `[ i64 len | bytes | NUL ]` layout every string carries), so a
    // `catch e : X { … e.message … }` reads a valid `string` with an O(1)
    // length. Held in a thread-local that frees the previous message on
    // the next throw: the polling model keeps at most one exception per
    // thread in flight, so the buffer stays valid for the whole
    // throw→catch window. `alloc_string_raw` (not the raising variant)
    // avoids recursing back into the throw path on the unreachable OOM of
    // a tiny message.
    // Allocate first, then swap in: the assignment drops (frees) the
    // previous `MsgBuf`. On OOM (unreachable for a tiny message) `fresh`
    // is null, the placeholder message becomes null, and the catch-side
    // `e.message` reads back as the empty string — no crash.
    let fresh = crate::marshal::alloc_string_raw(msg_bytes);
    MESSAGE_BUF.with(|cell| *cell.borrow_mut() = MsgBuf(fresh));
    let msg_ptr = fresh;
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

    /// Owned message buffer paired with the placeholder. Replaced on each
    /// native throw — assigning a new [`MsgBuf`] drops (and frees) the
    /// previous one, and the thread-local's own drop frees the last buffer
    /// at thread exit, so at most one heap-allocated message lives per
    /// thread and none leaks.
    static MESSAGE_BUF: RefCell<MsgBuf> = const { RefCell::new(MsgBuf(ptr::null())) };
}

/// Owns one length-prefixed exception-message buffer (`[ i64 len | bytes |
/// NUL ]`, pointer at the bytes). Frees it at the libc base — `STRING_HEADER`
/// bytes before the data pointer — on replacement and on thread exit.
///
/// The raw pointer makes `MsgBuf` `!Send` / `!Sync`, which is intentional:
/// it lives only inside the `MESSAGE_BUF` thread-local and must never cross
/// a thread boundary (each thread owns its own buffer).
struct MsgBuf(*const c_char);

impl Drop for MsgBuf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a data pointer from `alloc_string_raw`;
            // the libc allocation starts `STRING_HEADER` bytes before it.
            unsafe { libc::free(self.0.sub(STRING_HEADER) as *mut libc::c_void) };
        }
    }
}

/// Byte size of the string length header (`marshal::alloc_string_raw`).
const STRING_HEADER: usize = axle_common::limits::STRING_HEADER_SIZE as usize;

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

/// Re-stash a previously-snapshotted native exception: rebuild a fresh
/// message buffer + placeholder from the owned bytes, then stash with the
/// already-known class id (no name→id lookup). Used by the awaiter when it
/// consumes a coroutine that threw a native exception, so the catch reads
/// the message that machine threw — not whatever later overwrote the cell.
///
/// # Safety
/// Touches this thread's exception slot, placeholder and message buffer.
pub(crate) unsafe fn restash_native(bytes: &[u8], class_id: u32) {
    let fresh = crate::marshal::alloc_string_raw(bytes);
    MESSAGE_BUF.with(|cell| *cell.borrow_mut() = MsgBuf(fresh));
    let placeholder = PLACEHOLDER.with(|cell| {
        // SAFETY: thread-local, single-threaded mutation; the only readers
        // are the LLVM-emitted field GEPs after this stash returns.
        let p = &mut *cell.get();
        p.message = fresh;
        p.type_id = class_id as i32;
        cell.get() as *mut u8
    });
    __axle_throw(placeholder, class_id);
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

    /// A second native throw replaces the first message in the
    /// thread-local buffer (and drops the first `CString` — no per-throw
    /// leak). Reading the placeholder after the second throw yields the
    /// second message.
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

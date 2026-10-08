//! Native-FFI throw bridge.
//!
//! Entry: `#[axle_native]` Rust code calls `axle_native_throw(class, msg)`
//! (its C-ABI callers, including codegen-emitted `throw` sites, hand over
//! NUL-terminated pointers) or [`throw_native_str`] (same-crate callers
//! that already own `(class, message)` as `&str`, e.g.
//! [`crate::marshal::raise`] — no CString round trip). Exit: both funnel
//! through [`resolve_class_id`] (name → id via [`super::registry`]) and
//! [`stash_native_throw`], which fills [`super::payload`]'s placeholder and
//! stashes the pair via [`super::slot::__axle_throw`]. Codegen's post-call
//! poll then dispatches normally.
//!
//! The storage that throw writes into is [`super::payload`]'s; what lives here
//! is the naming — how a class name becomes an id, and what happens when it
//! has none.

use std::cell::UnsafeCell;
use std::ffi::CStr;
use std::os::raw::c_char;
use std::str;

use axle_common::abi::NO_CLASS_ID;
use axle_common::lang::exception_name;

use super::free::free_exception;
use super::slot::{__axle_throw, current_class_id, current_exception_ptr, take_exception_full};
use super::{payload, registry, verbose};
use crate::{diag, marshal};

/// Longest class name [`UnplacedClass`] keeps whole; the stdlib's longest is
/// `ConcurrentModificationException`, and a name past this is truncated rather
/// than growing the cell.
const UNPLACED_CLASS_CAP: usize = 64;

/// The short name of the last throw the registry could not place — the only
/// trace of its class, since it carries no id.
///
/// Bytes by value, not a `String`: an owning thread-local needs a destructor,
/// which links std's TLS teardown into every compiled program.
struct UnplacedClass {
    bytes: [u8; UNPLACED_CLASS_CAP],
    len: usize,
}

impl UnplacedClass {
    const EMPTY: Self = Self {
        bytes: [0; UNPLACED_CLASS_CAP],
        len: 0,
    };

    /// Keep `name`, truncated at a UTF-8 boundary so the read back is a `str`.
    fn set(&mut self, name: &str) {
        let mut len = name.len().min(UNPLACED_CLASS_CAP);
        while len > 0 && !name.is_char_boundary(len) {
            len -= 1;
        }
        self.bytes[..len].copy_from_slice(&name.as_bytes()[..len]);
        self.len = len;
    }

    fn get(&self) -> Option<&str> {
        str::from_utf8(&self.bytes[..self.len])
            .ok()
            .filter(|s| !s.is_empty())
    }
}

thread_local! {
    /// Written on a registry miss, cleared on a hit so the terminal reporter
    /// never reads a stale name.
    static UNPLACED_CLASS: UnsafeCell<UnplacedClass> = const {
        UnsafeCell::new(UnplacedClass::EMPTY)
    };
}

/// Resolve `class_name` to a registered class id, keeping the name for
/// [`unplaced_class_name`] on a miss (dispatch then skips every user `catch`
/// and unwinds into `axle_unhandled_exception`). Shared by
/// [`axle_native_throw`] and [`throw_native_str`].
///
/// A miss against an *empty* registry is a program with no handler, not a gap,
/// and the terminal report names the class from the stash — nothing is said.
fn resolve_class_id(class_name: &str) -> u32 {
    let short = exception_name::short(class_name);
    match registry::id_for_name(class_name) {
        Some(id) => {
            set_unplaced_class("");
            id
        }
        None => {
            set_unplaced_class(short);
            if !registry::is_empty() {
                diag::report(format_args!(
                    "`{short}` is not in this program's class table — no catch matches it"
                ));
            }
            NO_CLASS_ID
        }
    }
}

/// The class name of the pending throw when its id is `NO_CLASS_ID` — the
/// terminal reporter's fallback for the throws [`registry::name_for_id`]
/// cannot answer for.
pub(crate) fn unplaced_class_name() -> Option<String> {
    // SAFETY: thread-local, single-threaded mutation, and no `&mut` is live
    // across this read — `set_unplaced_class` returns before any caller looks.
    UNPLACED_CLASS.with(|c| unsafe { (*c.get()).get() }.map(str::to_string))
}

fn set_unplaced_class(name: &str) {
    // SAFETY: as above, on the write side.
    UNPLACED_CLASS.with(|c| unsafe { (*c.get()).set(name) });
}

/// Stash `message` as this thread's pending native exception under `class_id`
/// — the single point [`axle_native_throw`], [`throw_native_str`] and
/// [`restash_native`] all route through.
///
/// # Safety
/// [`payload::stash`]'s contract.
unsafe fn stash_native_throw(class_id: u32, message: &[u8]) {
    let placeholder = unsafe { payload::stash(class_id, message) };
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
        // The stash is cleared, never left alone: it describes the *pending*
        // throw, and a null name has none to describe. Skipping the clear would
        // let the terminal report for this throw print the class of an earlier
        // one on the same thread — a name that belongs to a throw already gone.
        set_unplaced_class("");
        NO_CLASS_ID
    } else {
        match CStr::from_ptr(class_name_ptr).to_str() {
            Ok(name) => resolve_class_id(name),
            Err(_) => {
                // Non-UTF-8 is unreachable through a codegen-written literal, so
                // there is no name to report; the clean is the same obligation as
                // the null path above.
                set_unplaced_class("");
                NO_CLASS_ID
            }
        }
    };
    // Mirror the diagnostic on stderr only under the verbose gate. A caught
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
        diag::report(format_args!("[{class}] {msg}"));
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
        diag::report(format_args!("[{class_name}] {message}"));
    }
    stash_native_throw(class_id, message.as_bytes());
}

/// Stash a `TimeoutException` in this thread's exception slot. The
/// expiry edge of `t.timeout(ms)` calls it after cancelling the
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
    marshal::raise(exception_name::TIMEOUT, "operation timed out");
}

/// A pending native throw lifted off this thread's placeholder, together with
/// the class name it was reported under.
///
/// Both halves are copied for one reason: the placeholder and the name stash
/// are single per-thread cells, and the next native throw on this thread
/// overwrites what an earlier one left. An awaiter that resumed a machine
/// several throws later would otherwise report the second throw's class
/// against the first throw's message.
pub(crate) struct NativeCapture {
    message: Vec<u8>,
    class_name: Option<String>,
}

/// Take this thread's pending native throw as an owned capture, or `None` when
/// the pending exception is a user heap object — its pointer is independently
/// owned and needs no snapshot.
///
/// # Safety
/// [`payload::snapshot_if_native`]'s contract: call before the slot is taken.
pub(crate) unsafe fn capture_native() -> Option<NativeCapture> {
    let message = unsafe { payload::snapshot_if_native() }?;
    Some(NativeCapture {
        message,
        class_name: unplaced_class_name(),
    })
}

/// Re-stash a captured native throw: rebuild the placeholder and the message
/// buffer from the owned bytes, then restore the class name the capture took
/// with it (no name→id lookup — the id is already known).
///
/// Used by the awaiter when it consumes a machine that threw a native
/// exception, so the catch reads the message *that* machine threw.
///
/// # Safety
/// Touches this thread's exception slot, placeholder and message buffer.
pub(crate) unsafe fn restash_native(capture: &NativeCapture, class_id: u32) {
    match &capture.class_name {
        Some(name) => set_unplaced_class(name),
        None => set_unplaced_class(""),
    }
    stash_native_throw(class_id, &capture.message);
}

/// Take this thread's pending throw as the `(class, message)` pair a consumer on
/// another thread can raise, or `None` when the slot is empty. The slot is
/// cleared, and a heap-thrown object is freed, since no catch on this thread
/// will bind it.
///
/// The pair rather than the object: an offload worker's exception slot dies
/// with the job, so the carrier settling the row re-raises the two strings with
/// [`crate::marshal::raise`].
///
/// # Why the capture comes first
///
/// A native throw the registry missed carries its name in the stash and no id,
/// so [`registry::name_for_id`] alone would report a class-less `Exception`;
/// [`capture_native`] reads the name while the slot still holds it. Any other
/// throw captures no name and falls through to the id.
///
/// # Safety
/// Reads and clears this thread's exception slot; [`payload::message_of`]'s
/// contract on the pending object, which this frees before returning.
pub(crate) unsafe fn take_pending_exception_pair() -> Option<(String, String)> {
    let ptr = current_exception_ptr();
    if ptr.is_null() {
        return None;
    }
    let class_id = current_class_id();
    // SAFETY: the caller's contract — the snapshot precedes the take below.
    let native = unsafe { capture_native() };
    let class = native
        .as_ref()
        .and_then(|capture| capture.class_name.clone())
        .or_else(|| registry::name_for_id(class_id))
        .or_else(unplaced_class_name)
        .unwrap_or_else(|| exception_name::BASE.to_string());
    let message = match &native {
        Some(capture) => String::from_utf8_lossy(&capture.message).into_owned(),
        // SAFETY: the pending object, read before the take and its free below.
        None => unsafe { payload::message_of(ptr) }
            .unwrap_or_default()
            .to_string(),
    };
    // Last, because both reads above went through the slot: this clears it.
    let taken = take_exception_full();
    if native.is_none() {
        // SAFETY: a user heap exception, independently owned, and this is its
        // last owner — the pair above is what the carrier raises from.
        unsafe { free_exception(taken.ptr) };
    }
    Some((class, message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exception::payload::ExceptionPayload;
    use crate::exception::slot;

    /// `axle_native_throw` writes the message into the placeholder at the
    /// same offsets codegen's field-read GEPs use, so `e.message` /
    /// `e.__type_id` from a catch block see the populated values.
    #[test]
    fn native_throw_populates_message_and_type_id() {
        unsafe {
            slot::reset();
            registry::axle_register_exception_class(c"NativeThrowProbe".as_ptr(), 314);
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
            registry::axle_register_exception_class(c"NativeThrowGrowth".as_ptr(), 91);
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
            registry::axle_register_exception_class(c"NativeThrowProbe2".as_ptr(), 271);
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
            registry::axle_register_exception_class(c"NativeThrowProbe3".as_ptr(), 555);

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
            registry::axle_register_exception_class(c"RaisePlainProbe".as_ptr(), 778);
            marshal::raise("RaisePlainProbe", "plain message");
            let p = slot::current_exception_ptr() as *const ExceptionPayload;
            assert_eq!(
                CStr::from_ptr((*p).message).to_str().unwrap(),
                "plain message"
            );
            slot::axle_take_exception();
        }
    }

    /// `crate::marshal::raise` truncates a message containing an interior
    /// NUL at the first NUL byte and appends an ellipsis — the same fallback a
    /// NUL-terminated C string boundary applies — preserving
    /// `snapshot_if_native`'s "no interior NUL" invariant although `raise`
    /// hands the message over without a `CString` round trip.
    #[test]
    fn raise_truncates_message_with_interior_nul() {
        unsafe {
            slot::reset();
            registry::axle_register_exception_class(c"RaiseNulProbe".as_ptr(), 779);
            marshal::raise("RaiseNulProbe", "abc\0def");
            let p = slot::current_exception_ptr() as *const ExceptionPayload;
            assert_eq!(CStr::from_ptr((*p).message).to_str().unwrap(), "abc…");
            slot::axle_take_exception();
        }
    }

    /// A capture taken at capture time survives a *second* native throw on
    /// the same thread (which overwrites the placeholder and frees the first
    /// message buffer). Re-stashing the capture reproduces the original
    /// message and class — the property the coroutine scheduler relies on
    /// when two throwing machines settle in one pass.
    #[test]
    fn capture_survives_second_native_throw_and_restashes() {
        unsafe {
            slot::reset();
            registry::axle_register_exception_class(c"ProbeA".as_ptr(), 100);
            registry::axle_register_exception_class(c"ProbeB".as_ptr(), 200);

            // Machine A throws; the scheduler captures before the next throw.
            axle_native_throw(c"ProbeA".as_ptr(), c"message A".as_ptr());
            let class_a = slot::current_class_id();
            let snap_a = capture_native().expect("A is a native throw");
            slot::axle_take_exception();
            assert_eq!(snap_a.message, b"message A");

            // Machine B throws — overwrites the placeholder, frees A's buffer.
            axle_native_throw(c"ProbeB".as_ptr(), c"message B".as_ptr());
            let snap_b = capture_native().expect("B is a native throw");
            slot::axle_take_exception();
            assert_eq!(snap_b.message, b"message B");

            // A's awaiter re-stashes from the owned capture: it must read A.
            restash_native(&snap_a, class_a);
            let p = slot::current_exception_ptr() as *const ExceptionPayload;
            assert_eq!(CStr::from_ptr((*p).message).to_str().unwrap(), "message A");
            assert_eq!((*p).type_id as u32, 100);
            slot::axle_take_exception();
        }
    }

    /// A throw the registry cannot place keeps its class name across a
    /// capture, so the terminal report names the class *this* throw carried
    /// rather than whatever a later throw on the same thread left in the
    /// stash.
    ///
    /// The message and the name are two per-thread cells with the same
    /// overwrite hazard; a capture that copied only the first would report
    /// the second throw's class against the first throw's text.
    #[test]
    fn capture_keeps_the_unplaced_class_name_across_a_later_throw() {
        unsafe {
            slot::reset();

            axle_native_throw(c"NoSuchClassA".as_ptr(), c"message A".as_ptr());
            let class_a = slot::current_class_id();
            let snap_a = capture_native().expect("A is a native throw");
            slot::axle_take_exception();

            axle_native_throw(c"NoSuchClassB".as_ptr(), c"message B".as_ptr());
            slot::axle_take_exception();

            restash_native(&snap_a, class_a);
            assert_eq!(unplaced_class_name().as_deref(), Some("NoSuchClassA"));
            slot::axle_take_exception();
        }
    }

    /// A user heap exception (pointer ≠ placeholder) is not captured —
    /// its object is independently owned, so `capture_native` returns
    /// `None` and the stash carries the raw pointer.
    #[test]
    fn heap_exception_is_not_captured() {
        unsafe {
            slot::reset();
            __axle_throw(0xcafe as *mut u8, 7);
            assert!(capture_native().is_none());
            slot::axle_take_exception();
        }
    }

    /// A handoff runs the call on a worker whose exception slot dies with the
    /// job, so what crosses to the carrier is the `(class, message)` pair — and
    /// taking it must leave no pending throw behind, or the carrier would poll a
    /// second time and dispatch the same throw into an unrelated frame.
    #[test]
    fn test_take_pending_exception_pair_yields_class_and_message_and_clears_slot() {
        unsafe {
            slot::reset();
            registry::axle_register_exception_class(c"HalfPairProbe".as_ptr(), 641);
            axle_native_throw(c"HalfPairProbe".as_ptr(), c"the message".as_ptr());
            let (class, message) = take_pending_exception_pair().expect("a pending throw");
            assert_eq!(class, "HalfPairProbe");
            assert_eq!(message, "the message");
            assert!(
                !slot::axle_has_exception(),
                "the pair is the throw's last owner — the slot must be empty after"
            );
        }
    }

    /// A throw the registry could not place carries its class name in the stash
    /// and no id at all, so the pair has to read the name before the take — the
    /// `capture_native`-first ordering this function rests on. Reading the id
    /// alone would report the base class against a throw that named its own.
    #[test]
    fn test_take_pending_exception_pair_names_a_class_the_registry_missed() {
        unsafe {
            slot::reset();
            axle_native_throw(c"HalfUnplacedProbe".as_ptr(), c"the message".as_ptr());
            let (class, message) = take_pending_exception_pair().expect("a pending throw");
            assert_eq!(class, "HalfUnplacedProbe");
            assert_eq!(message, "the message");
        }
    }

    /// An empty slot is the ordinary state of a worker whose call returned
    /// normally, and it must read as "no throw" rather than as a class-less
    /// exception the carrier would raise into a caller that never saw one.
    #[test]
    fn test_take_pending_exception_pair_on_empty_slot_is_none() {
        unsafe {
            slot::reset();
            assert!(take_pending_exception_pair().is_none());
        }
    }
}

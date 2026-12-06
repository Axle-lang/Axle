//! Terminal abort paths.
//!
//! `axle_unhandled_exception` is reached when a pending exception
//! escapes `main`; `axle_panic_msg`, `axle_panic_oob` and
//! `axle_panic_narrow` are the codegen-emitted traps for guards that can't
//! arise from user-throwable code (bad array size, `INT_MIN / -1`, runtime
//! division by zero, out-of-bounds index, a narrowing that does not fit).
//! All four diverge via libc's `exit(1)`.
//!
//! libc's and not `std::process::exit`, for the reason
//! [`crate::ffi`]'s entry points give: the Rust one is reachable from the
//! panic printer, so naming it here is a link edge every compiled program
//! follows — including one that never traps. Every write through
//! `axle_printf_*` has already flushed, so nothing is lost by leaving
//! through libc.

use core::fmt::{self, Display, Formatter};
use core::{slice, str};

use axle_common::abi::narrow_trap::{Reading, Readings};

use super::{native_throw, payload, registry, slot};
use crate::{arena, diag};

/// Terminal abort path. Called by the codegen epilogue when an exception
/// reaches a function with no enclosing try-scope and no outer caller
/// (i.e. `main` returns with the slot still set). Prints the diagnostic,
/// releases the arena, and exits non-zero.
///
/// The line is the only account of the failure its reader gets, so it carries
/// the class and the `message`. The class comes from the id, or — for a native
/// raise in a program whose prologue registered nothing — from the name kept at
/// the throw.
///
/// # Safety
/// Dereferences the pending exception object for its `message`; it is alive
/// until this function exits the process.
#[no_mangle]
pub unsafe extern "C" fn axle_unhandled_exception() -> ! {
    let ptr = slot::current_exception_ptr();
    let class_id = slot::current_class_id();
    let class = registry::name_for_id(class_id).or_else(native_throw::unplaced_class_name);
    // SAFETY: the pending exception object, read before the free below.
    let message = unsafe { payload::message_of(ptr) };
    match (class, message) {
        (Some(class), Some(message)) => {
            diag::report(format_args!("unhandled exception {class}: {message}"))
        }
        (Some(class), None) => diag::report(format_args!("unhandled exception {class}")),
        // Neither the id nor the throw named a class.
        (None, message) => diag::report(format_args!(
            "unhandled exception (class_id={class_id}): {}",
            message.unwrap_or("<no message>")
        )),
    }
    // The exception reached `main` uncaught — no catch binding will ever own
    // it, so free it here (the unhandled handoff) and an uncaught-throw program
    // stays leak-clean under a detector; null and the native placeholder skip.
    // SAFETY: `ptr` is the pending exception object, consumed exactly once —
    // the process aborts immediately after, so no other owner can observe it.
    unsafe { super::free_exception(ptr) };
    // Release the thread-local arena before exiting so leak detectors
    // (valgrind, ASAN, heap-track) don't flag the freelist chunks as
    // still-reachable. The kernel reclaims on exit anyway, but staying
    // quiet under the leak-check tools is worth the one extra call.
    arena::axle_arena_free_all();
    // SAFETY: libc's `exit`, which does not return.
    unsafe { libc::exit(1) }
}

/// Codegen-side panic path: print a NUL-terminated message to stderr and
/// abort with exit 1. Used by guards that can't arise from
/// user-throwable code (array size <= 0, `INT_MIN / -1`, division by
/// zero on a runtime divisor, …) so the user sees the actual reason
/// instead of the generic "unhandled exception at 0x0".
///
/// # Safety
/// `msg` must point to a NUL-terminated UTF-8 byte sequence living long
/// enough for the print. Codegen passes module-global string constants,
/// so the lifetime is the program's. The 4096-byte cap matches
/// `strlen`-class behaviour: a missing NUL inside a mapped page is
/// truncated rather than walked unbounded, and a NUL-free buffer that
/// runs into an unmapped page within that cap faults exactly like libc
/// `strlen` would.
#[no_mangle]
pub unsafe extern "C" fn axle_panic_msg(msg: *const u8) -> ! {
    const MAX_LEN: usize = 4096;
    // Borrowed pieces only: this path promises not to allocate (`diag`).
    let (text, truncated) = if msg.is_null() {
        ("panic", "")
    } else {
        let mut len = 0usize;
        while len < MAX_LEN && *msg.add(len) != 0 {
            len += 1;
        }
        let bytes = slice::from_raw_parts(msg, len);
        (
            str::from_utf8(bytes).unwrap_or("panic (non-utf8 message)"),
            if len == MAX_LEN {
                "\u{2026}(truncated)"
            } else {
                ""
            },
        )
    };
    diag::report(format_args!("{text}{truncated}"));
    // SAFETY: libc's `exit`, which does not return.
    unsafe { libc::exit(1) }
}

/// `axle_panic_oob(index, len) -> !` — the trap codegen emits when an
/// `arr[i]` bounds guard fails on a statically-sized array. Naming the
/// offending index and length is why this is distinct from
/// `axle_panic_msg` (whose argument is a static string). Diverges by
/// libc's `exit(1)`.
///
/// # Safety
/// Pure value arguments; no pointer dereference. `unsafe extern "C"` only
/// to match the codegen-declared FFI signature.
#[no_mangle]
pub unsafe extern "C" fn axle_panic_oob(index: i64, len: i64) -> ! {
    diag::report(format_args!("index {index} out of bounds for length {len}"));
    // SAFETY: libc's `exit`, which does not return.
    unsafe { libc::exit(1) }
}

/// `axle_panic_narrow(value, lo, hi, unsigned) -> !` — the trap a
/// `narrowChecked<T>(x)` emits when `x` is not a value `T` holds. The bounds
/// are passed rather than the type's name because they *are* the claim the
/// program made and the reason it failed; the compile-time diagnostic for a
/// provable miss names the type instead.
///
/// The three words are 64 bits each and their reading is not: a `u64` bound
/// does not fit an `i64`, and printing it signed reports `0..=-1`. `unsigned`
/// carries that reading — bit 0 for the value, bit 1 for the window.
/// Diverges by libc's `exit(1)`.
///
/// # Safety
/// Pure value arguments; no pointer dereference. `unsafe extern "C"` only
/// to match the codegen-declared FFI signature.
#[no_mangle]
pub unsafe extern "C" fn axle_panic_narrow(value: i64, lo: i64, hi: i64, unsigned: i64) -> ! {
    // The reading word is taken apart by its own type, not by two masks
    // spelled here: codegen builds it through the same `Readings`, so a bit
    // cannot come to mean one thing on each side of the call.
    let readings = Readings::from_word(unsigned);
    let value = Word::read_as(value, readings.value_is_unsigned());
    let window_unsigned = readings.window_is_unsigned();
    let (lo, hi) = (
        Word::read_as(lo, window_unsigned),
        Word::read_as(hi, window_unsigned),
    );
    diag::report(format_args!(
        "cannot narrow {value} — the target holds {lo}..={hi}"
    ));
    // SAFETY: libc's `exit`, which does not return.
    unsafe { libc::exit(1) }
}

/// A 64-bit word and the reading its type gives it.
struct Word {
    bits: i64,
    reading: Reading,
}

impl Word {
    /// `bits` read as a `u64` when `is_unsigned`, as an `i64` otherwise.
    fn read_as(bits: i64, is_unsigned: bool) -> Self {
        let reading = if is_unsigned {
            Reading::Unsigned
        } else {
            Reading::Signed
        };
        Self { bits, reading }
    }
}

impl Display for Word {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.reading {
            Reading::Unsigned => write!(f, "{}", self.bits as u64),
            Reading::Signed => write!(f, "{}", self.bits),
        }
    }
}

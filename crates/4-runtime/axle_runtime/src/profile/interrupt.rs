//! How a profiled run ends, and the once-only arming of the two paths that
//! end it.
//!
//! # Pipeline role
//!
//! `atexit` covers a program that returns from `main`. A `SIGINT` handler
//! covers the one that does not — a game, a server, anything with a main loop
//! — stopped by the profiler's deadline or by the user's Ctrl-C, which would
//! otherwise die with everything it measured still in memory. What carries the
//! request is the platform's: a `SIGINT` on unix, a named event on Windows.
//!
//! # Entry / exit invariants
//!
//! Entry: [`arm_once`] is reached from the first profiling hook, on the thread
//! that hit it. Exit: the dump's destination is resolved by
//! [`super::dump::prime`] while the process is still single-threaded, `atexit`
//! is armed exactly once, and a writer thread waits for the stop request,
//! writes the dump, and stops the process.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::{diag, os_thread, thread_names};

#[cfg(unix)]
#[path = "stop_signal.rs"]
mod stop_request;
#[cfg(windows)]
#[path = "stop_event.rs"]
mod stop_request;

/// Set once the exit paths are armed, so arming happens on the first call and
/// not on every one.
static ARMED: AtomicBool = AtomicBool::new(false);

pub(super) fn armed() -> bool {
    ARMED.load(Ordering::SeqCst)
}

/// Arm the exit paths, once for the process.
pub(super) fn arm_once() {
    if ARMED.swap(true, Ordering::SeqCst) {
        return;
    }
    // Before the interrupt writer below exists, and before any user thread
    // can: the destination comes from the environment, and that read is only
    // sound while this process is single-threaded.
    super::dump::prime();
    // SAFETY: `dump::at_exit` is an `extern "C"` fn taking no arguments, which
    // is what `atexit` requires, and it only reads this module's statics.
    unsafe {
        libc::atexit(super::dump::at_exit);
    }
    stop_request::arm();
}

/// Start the thread that turns a stop request into a dump.
///
/// `wait_for_stop` blocks until the platform's request arrives and answers
/// whether it did; `false` means the wait could not be honoured, and the thread
/// ends without touching the run.
///
/// Spawned through the runtime's own thread seam, not `std::thread::Builder`,
/// whose spawn the linker would follow into `std`'s backtrace printer in every
/// instrumented build.
///
/// A refused thread is reported and the process stopped, through
/// [`crate::diag`] and not a panic, which cannot unwind across the `extern "C"`
/// hook this arms from. Carrying on would end the run on its stop request with
/// an empty file, which reads as nothing having taken any time.
fn spawn_dump_writer(wait_for_stop: impl FnOnce() -> bool + Send + 'static) {
    let writer = os_thread::spawn(thread_names::PROFILE_WRITER, move || {
        if !wait_for_stop() {
            return;
        }
        super::dump::write_dump();
        // The stopped program has no reason to carry on, and `_exit` skips the
        // `atexit` hook that would write the dump a second time. That also skips
        // libc's stream flush, so the buffered stdout the program wrote through
        // `fputs` is flushed here.
        // SAFETY: a null stream flushes every open output stream; `_exit` then
        // ends the process, and the dump is already on disk.
        unsafe {
            libc::fflush(core::ptr::null_mut());
            libc::_exit(STOPPED_EXIT_CODE)
        };
    });
    if writer.is_none() {
        diag::abort_with_diag(format_args!(
            "the platform refused the profile dump-writer thread; a stop \
             request would end this run with nothing on disk"
        ));
    }
}

/// The exit status of a run ended by a stop request: `128 + SIGINT`, the shell's
/// convention for a process an interrupt ended, on every platform.
const STOPPED_EXIT_CODE: libc::c_int = 130;

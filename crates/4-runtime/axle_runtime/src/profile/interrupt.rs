//! How a profiled run ends, and the once-only arming of the two paths that
//! end it.
//!
//! # Pipeline role
//!
//! `atexit` covers a program that returns from `main`. A `SIGINT` handler
//! covers the one that does not — a game, a server, anything with a main loop
//! — stopped by the profiler's deadline or by the user's Ctrl-C, which would
//! otherwise die with everything it measured still in memory.
//!
//! # Entry / exit invariants
//!
//! Entry: [`arm_once`] is reached from the first profiling hook, on the thread
//! that hit it. Exit: the dump's destination is resolved by
//! [`super::dump::prime`] while the process is still single-threaded, `atexit`
//! is armed exactly once, and on unix a writer thread waits for the interrupt,
//! writes the dump, and stops the process.

use core::sync::atomic::{AtomicBool, Ordering};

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
    #[cfg(unix)]
    {
        // Through a pointer, not straight to an integer: a function *item* is
        // zero-sized, so casting it directly is a coercion the compiler has to
        // infer rather than a value the code names.
        let handler = on_sigint as *const ();
        // SAFETY: `on_sigint` sets one atomic and returns — the only thing a
        // handler may safely do here.
        unsafe {
            libc::signal(libc::SIGINT, handler as libc::sighandler_t);
        }
        spawn_interrupt_writer();
    }
}

/// Set by the `SIGINT` handler, read by the writer thread.
#[cfg(unix)]
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// How often the writer thread asks whether the interrupt arrived.
///
/// A bound on how long a Ctrl-C takes to produce a file, traded against an
/// atomic load this often for the life of a profiled run.
#[cfg(unix)]
const POLL_INTERVAL_MS: i64 = 20;

/// The `SIGINT` handler: one atomic store, and nothing else.
///
/// **It must not write the dump itself.** A handler interrupts whichever thread
/// took the signal wherever it was, and writing the dump allocates: a signal
/// landing inside `malloc` would deadlock on the allocator's own lock. So the
/// handler only says *that* it happened, and a thread of its own does the work.
#[cfg(unix)]
extern "C" fn on_sigint(_sig: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// A thread that waits for the interrupt and writes the dump.
///
/// Polling rather than a self-pipe: one atomic load every [`POLL_INTERVAL_MS`],
/// where a pipe would need a descriptor and a write from the handler — one more
/// thing that can fail inside a signal.
///
/// Spawned through the runtime's own thread seam, not `std::thread::Builder`,
/// whose spawn the linker would follow into `std`'s backtrace printer in every
/// instrumented build.
///
/// A refused thread is reported and the process stopped — through
/// [`crate::diag`], not a panic, which cannot unwind across the `extern "C"`
/// hook this arms from. Carrying on would end the run on its Ctrl-C with an
/// empty file, which reads as nothing having taken any time.
#[cfg(unix)]
fn spawn_interrupt_writer() {
    // Here rather than at file scope: unix-only, and the writer is the one user.
    use crate::{diag, os_sleep, os_thread, thread_names};

    let writer = os_thread::spawn(thread_names::PROFILE_WRITER, || {
        loop {
            if INTERRUPTED.load(Ordering::SeqCst) {
                super::dump::write_dump();
                // The interrupted program has no reason to carry on, and `_exit`
                // skips the `atexit` hook that would write the dump a second time.
                // SAFETY: ends the process; the dump is already on disk.
                unsafe { libc::_exit(130) };
            }
            os_sleep::sleep_millis(POLL_INTERVAL_MS);
        }
    });
    if writer.is_none() {
        diag::abort_with_diag(format_args!(
            "the platform refused the profile dump-writer thread; an \
             interrupt would stop this run with nothing on disk"
        ));
    }
}

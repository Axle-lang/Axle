//! The unix stop request: `SIGINT`, from the supervisor's deadline or the user's
//! Ctrl-C.
//!
//! Entry: [`arm`] from [`super::interrupt`], single-threaded. Exit: the handler
//! is installed and a writer thread waits for it.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::{diag, os_sleep};

/// Set by the `SIGINT` handler, read by the writer thread.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// How often the writer thread asks whether the interrupt arrived.
///
/// A bound on how long a Ctrl-C takes to produce a file, traded against an
/// atomic load this often for the life of a profiled run.
const POLL_INTERVAL_MS: i64 = 20;

/// The `SIGINT` handler: one atomic store, and nothing else.
///
/// **It must not write the dump itself.** A handler interrupts whichever thread
/// took the signal wherever it was, and writing the dump allocates: a signal
/// landing inside `malloc` would deadlock on the allocator's own lock. So the
/// handler only says *that* it happened, and a thread of its own does the work.
extern "C" fn on_sigint(_sig: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// Install the handler and start the thread that answers it.
///
/// Polling rather than a self-pipe: one atomic load every [`POLL_INTERVAL_MS`],
/// where a pipe would need a descriptor and a write from the handler — one more
/// thing that can fail inside a signal.
pub(super) fn arm() {
    // Through a pointer, not straight to an integer: a function *item* is
    // zero-sized, so casting it directly is a coercion the compiler has to
    // infer rather than a value the code names.
    let handler = on_sigint as *const ();
    // SAFETY: `on_sigint` sets one atomic and returns — the only thing a
    // handler may safely do here.
    let previous = unsafe { libc::signal(libc::SIGINT, handler as libc::sighandler_t) };
    if previous == libc::SIG_ERR {
        diag::abort_with_diag(format_args!(
            "the platform refused the profile stop handler; a stop request would end \
             this run with nothing on disk"
        ));
    }
    super::spawn_dump_writer(|| {
        while !INTERRUPTED.load(Ordering::SeqCst) {
            os_sleep::sleep_millis(POLL_INTERVAL_MS);
        }
        true
    });
}

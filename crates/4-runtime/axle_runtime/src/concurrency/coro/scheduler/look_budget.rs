//! The reactor look budget: how often a thread that keeps progressing still
//! harvests the sockets armed beside its work.
//!
//! Entry: one call per carrier step. Exit: at most one non-blocking reactor
//! wait per [`STEPS_BETWEEN_REACTOR_LOOKS`] steps, its fired handles in `READY`.

use core::cell::Cell;
use core::time::Duration;

use crate::io_poller;

use super::reactor_advance::READY;

/// How many steps a thread that keeps progressing takes between two looks at the
/// reactor. A design bound: a look is one non-blocking syscall, so every step
/// would pay it, and never looking starves every armed socket for as long as
/// anything else on the thread has work.
pub(crate) const STEPS_BETWEEN_REACTOR_LOOKS: u32 = 16;

thread_local! {
    /// Steps taken since this thread last looked at the reactor.
    static STEPS_SINCE_LOOK: Cell<u32> = const { Cell::new(0) };
}

/// A non-blocking look at the reactor, taken every [`STEPS_BETWEEN_REACTOR_LOOKS`]
/// steps while a socket is armed.
///
/// The idle park is the only other place readiness is harvested, and a thread
/// reaches it only once a step makes no progress. A thread whose coroutines
/// resolve eagerly, or whose tasks never park, makes progress every step, so
/// without this look the sockets armed beside them are never told they are ready.
pub(crate) fn look_at_reactor_on_budget() {
    let due = STEPS_SINCE_LOOK.with(|steps| {
        let seen = steps.get().wrapping_add(1);
        if seen >= STEPS_BETWEEN_REACTOR_LOOKS {
            steps.set(0);
            true
        } else {
            steps.set(seen);
            false
        }
    });
    if due && io_poller::has_armed() {
        READY.with(|s| {
            s.with(Vec::new, |ready| {
                io_poller::wait_ready(Duration::ZERO, ready)
            })
        });
    }
}

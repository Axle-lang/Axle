//! The questions a thread asks of its own inbox before it parks, and the parks
//! that end when something is posted to it.
//!
//! Every function here reads this thread's inbox **if it has one**: a thread
//! that never built one has nothing anybody can post to, and asking must not
//! make it pay for one.

use alloc::sync::Arc;
use core::time::Duration;

use crate::os_sleep;

use super::slot::with_existing_inbox;

/// Whether anything was pushed on this thread's inbox since the last call — the
/// gate a carrier step reads before it takes the inbox's lock for each of its
/// drains. `false` on a thread with no inbox, which nothing can post to.
///
/// The answer is cleared by the asking, so a caller told `true` runs every
/// drain it gates: the handoff settle, the carried wakes and the loans.
pub(crate) fn take_posted() -> bool {
    with_existing_inbox(|carrier_inbox| carrier_inbox.take_posted()).unwrap_or(false)
}

/// Whether this carrier has anything on its way to its inbox — a handoff
/// submitted and not yet settled among it.
///
/// A peek, not a builder (see the module header).
pub(crate) fn has_outstanding() -> bool {
    with_existing_inbox(|carrier_inbox| carrier_inbox.has_outstanding()).unwrap_or(false)
}

/// Run `park`, a block on this thread's event queue, so that anything posted to
/// this thread's inbox ends it. A thread with no inbox has nothing that can be
/// posted, so `park` simply runs.
pub(crate) fn park_in_reactor(park: impl FnOnce()) {
    // Cloned so the slot is not borrowed across a block that can run for the
    // whole park.
    match with_existing_inbox(Arc::clone) {
        Some(carrier_inbox) => carrier_inbox.park_in_reactor(park),
        None => park(),
    }
}

/// The scheduler tick a timed condvar wait is rounded up to on Windows, whose
/// default timer period it is.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const COARSE_TICK: Duration = Duration::from_millis(16);

/// How late a timed wait on the inbox's condition variable may come back: the
/// platform serves its timeout at the scheduler's tick rather than at the
/// clock's resolution.
///
/// A design bound — Windows' default timer period, rounded up — and zero where
/// a timed wait is already served at the clock's resolution.
#[cfg(windows)]
const COARSE_WAIT: Duration = COARSE_TICK;
#[cfg(not(windows))]
const COARSE_WAIT: Duration = Duration::ZERO;

/// How a park that must end at a deadline `timeout` away spends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeadlinePark {
    /// On the inbox, for this long: far enough from the deadline that the wait's
    /// coarse tick cannot carry it past.
    Inbox(Duration),
    /// On the precise sleep, for the whole of it: the deadline is within one
    /// coarse tick.
    Precise(Duration),
}

/// Split a deadline-bound park against the inbox wait's granularity `coarse`.
fn deadline_park(timeout: Duration, coarse: Duration) -> DeadlinePark {
    match timeout.checked_sub(coarse) {
        Some(early) if !early.is_zero() => DeadlinePark::Inbox(early),
        _ => DeadlinePark::Precise(timeout),
    }
}

/// [`park_on_inbox`] for a park whose end is a deadline — a timer this thread
/// is owed, a sleep — rather than a ceiling, so arriving late is the error.
///
/// While the deadline is more than one coarse tick away the park waits on the
/// inbox and stops a tick early; the caller's loop parks again for the rest.
/// The last tick is slept on the precise sleep, after a look at the inbox:
/// whatever was posted before the look ends the park, and a post during that
/// tick waits at most the tick — the trade for a deadline served at the
/// clock's resolution on a platform whose condition variable cannot.
pub(crate) fn park_on_inbox_until(timeout: Duration) {
    match deadline_park(timeout, COARSE_WAIT) {
        DeadlinePark::Inbox(early) => park_on_inbox(early),
        DeadlinePark::Precise(left) => {
            let arrived = with_existing_inbox(|carrier_inbox| carrier_inbox.take_arrival());
            if arrived != Some(true) {
                os_sleep::sleep_at_least(left);
            }
        }
    }
}

/// Park the carrier until a worker kicks its inbox, or `timeout` elapses.
///
/// The length is the caller's; what this adds is the wake. See
/// [`super::mailbox`] for why the park cannot be stranded by a kick that lands
/// early or late.
pub(crate) fn park_on_inbox(timeout: Duration) {
    match with_existing_inbox(|carrier_inbox| carrier_inbox.wait(timeout)) {
        Some(()) => {}
        // Nothing will kick; a sleep, since returning at once would spin.
        None => os_sleep::sleep_at_least(timeout),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = COARSE_TICK;

    /// A deadline within one coarse tick is slept precisely: on the inbox's
    /// wait it would come back up to a whole tick late.
    #[test]
    fn test_deadline_park_within_a_tick_sleeps_precisely() {
        let near = Duration::from_millis(3);
        assert_eq!(deadline_park(near, TICK), DeadlinePark::Precise(near));
        assert_eq!(deadline_park(TICK, TICK), DeadlinePark::Precise(TICK));
    }

    /// A far deadline keeps the inbox's wake and stops one tick early, leaving
    /// the precise sleep the last tick.
    #[test]
    fn test_deadline_park_far_off_waits_on_the_inbox_a_tick_short() {
        let far = Duration::from_millis(40);
        assert_eq!(deadline_park(far, TICK), DeadlinePark::Inbox(far - TICK));
    }

    /// Where the wait is already precise, every park stays on the inbox.
    #[test]
    fn test_deadline_park_with_a_precise_wait_never_leaves_the_inbox() {
        let near = Duration::from_millis(3);
        assert_eq!(
            deadline_park(near, Duration::ZERO),
            DeadlinePark::Inbox(near)
        );
    }
}

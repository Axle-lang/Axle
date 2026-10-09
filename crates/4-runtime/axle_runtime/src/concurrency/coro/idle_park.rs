//! The idle park: where a carrier blocks when a full round made no progress,
//! and for how long. The door is chosen from what can wake this thread soonest
//! — a fired fd, a post to its inbox, an offload completion — and the length is
//! capped by the nearest timer, an external deadline and [`MAX_PARK`].

use core::time::Duration;

use super::READY;
use crate::coro::{offload, THREAD_POLL_TICK};
use crate::os_time::Monotonic;
use crate::thread::with_tasks;
use crate::{carrier_registry, inbox, injector, io_poller, os_sleep};

/// Park when a full round made no progress, until the nearest timer deadline,
/// on the door whose wake can end it soonest — see [`ParkSignals::door`].
pub(crate) fn park_idle() {
    park_with_cap(None);
}

/// [`park_idle`] capped by an external deadline (`wait_for`).
pub(crate) fn park_idle_until(cap: Monotonic) {
    park_with_cap(Some(cap));
}

/// Hard ceiling on a single park, even when the nearest timer is far off.
///
/// It bounds the two waits whose wake is not ordered against their test: the
/// offload condvar, which a completion published just before the wait began
/// never notifies, and the event-queue wait, which a fresh IO registration made
/// after it began does not join. Trading a periodic wakeup for bounded
/// responsiveness there is what it is for. The inbox waits do not lean on it:
/// their emptiness test and park share the producers' lock ([`inbox`]), so a
/// wake before the park is seen by the test.
pub(crate) const MAX_PARK: Duration = Duration::from_millis(50);

/// Where an idle park blocks: the door whose wake can end it soonest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParkDoor {
    /// The event queue, which a fired fd ends and a post to the inbox notifies.
    EventQueue,
    /// This thread's inbox, which every producer of this thread's work notifies.
    Inbox,
    /// The worker pool's process-wide completion condvar.
    OffloadCompletion,
    /// A plain sleep: nothing pending can notify this thread.
    PollTick,
}

/// What ends a park's length: a deadline this thread is owed, served at the
/// clock's resolution, or a ceiling — a tick, a reclaim, [`MAX_PARK`] — that
/// may run a little long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParkEnd {
    Deadline,
    Ceiling,
}

/// What an idle park can be woken by, read once per park.
#[derive(Debug, Clone, Copy)]
struct ParkSignals {
    /// An fd is armed on this thread's event queue.
    io_armed: bool,
    /// Work only this thread can act on will arrive on its inbox — see
    /// [`inbox::has_outstanding`].
    inbox_work: bool,
    /// A broadcast offload is outstanding; its worker notifies the condvar.
    offload: bool,
    /// A carrier of the pool, which a publish that picks it wakes on its inbox.
    takes_work: bool,
}

impl ParkSignals {
    fn read() -> Self {
        Self {
            io_armed: io_poller::has_armed(),
            inbox_work: inbox::has_outstanding(),
            offload: offload::has_pending(),
            takes_work: carrier_registry::peek_carrier().is_some(),
        }
    }

    /// The park's length when no timer is nearer: the ceiling when something will
    /// notify this thread, the poll tick when nothing can.
    fn idle_tick(self) -> Duration {
        if self.offload || self.inbox_work || self.takes_work {
            MAX_PARK
        } else {
            THREAD_POLL_TICK
        }
    }

    /// The inbox wins over an offload when both are outstanding: what arrives
    /// there is this thread's own work, where a completion only reaches the
    /// process-wide condvar, which is re-checked at the `MAX_PARK` cap anyway.
    fn door(self) -> ParkDoor {
        match self {
            Self { io_armed: true, .. } => ParkDoor::EventQueue,
            Self {
                inbox_work: true, ..
            } => ParkDoor::Inbox,
            Self { offload: true, .. } => ParkDoor::OffloadCompletion,
            Self {
                takes_work: true, ..
            } => ParkDoor::Inbox,
            _ => ParkDoor::PollTick,
        }
    }
}

fn park_with_cap(cap: Option<Monotonic>) {
    let now = Monotonic::now();
    let signals = ParkSignals::read();
    let timer = nearest_timer_deadline();
    let mut until = timer.unwrap_or_else(|| now.saturating_add(signals.idle_tick()));
    if let Some(cap) = cap {
        until = until.min(cap);
    }
    let deadline = match (timer, cap) {
        (Some(timer), Some(cap)) => Some(timer.min(cap)),
        (timer, cap) => timer.or(cap),
    };
    if let Some(left) = injector::own_reclaim_in() {
        until = until.min(now.saturating_add(left));
    }
    if until <= now {
        return;
    }
    let timeout = until.saturating_duration_since(now).min(MAX_PARK);
    // A park that ends at a deadline something is owed — rather than at a
    // tick, a reclaim or the ceiling — must not come back a coarse tick late.
    let ends = if deadline == Some(until) && timeout < MAX_PARK {
        ParkEnd::Deadline
    } else {
        ParkEnd::Ceiling
    };
    match signals.door() {
        // Only the fds that fired come back, into READY for the next
        // `advance_io_round`; a post to this thread's inbox meanwhile ends the
        // wait through the queue's notifier.
        ParkDoor::EventQueue => park_for_work(|| {
            inbox::park_in_reactor(|| {
                READY.with(|s| s.with(Vec::new, |r| io_poller::wait_ready(timeout, r)));
            });
        }),
        ParkDoor::Inbox => park_for_work(|| match ends {
            ParkEnd::Deadline => inbox::park_on_inbox_until(timeout),
            ParkEnd::Ceiling => inbox::park_on_inbox(timeout),
        }),
        ParkDoor::OffloadCompletion => offload::wait_for_completion(timeout),
        ParkDoor::PollTick => os_sleep::sleep_at_least(timeout),
    }
}

/// Run `park` — one a nudge of this thread's inbox ends — with this carrier
/// marked as waiting for work, after a last look at the injector.
///
/// The mark is what a publish reads to pick the carrier it wakes, and it is set
/// before the look: a publish either lands before it, and the look takes the
/// task, or reads the mark and nudges this inbox, whose park then returns at
/// once. On a thread that is no carrier both are no-ops and this is `park`.
fn park_for_work(park: impl FnOnce()) {
    let _waiting = carrier_registry::waiting_for_work();
    if injector::has_work_for_me() {
        return;
    }
    park();
}

fn nearest_timer_deadline() -> Option<Monotonic> {
    // No table is no deadline: the park then runs to its own cap, which is a
    // bounded wait and never a hang.
    with_tasks(|t| t.nearest_timer()).flatten()
}

#[cfg(test)]
mod tests {
    use super::{ParkDoor, ParkSignals, MAX_PARK};
    use crate::coro::THREAD_POLL_TICK;

    /// Nothing armed, nothing pending, no pool row.
    const QUIET: ParkSignals = ParkSignals {
        io_armed: false,
        inbox_work: false,
        offload: false,
        takes_work: false,
    };

    /// A handoff outstanding parks on the inbox its kick notifies, for the long
    /// ceiling — not on the poll tick, which would spin, and not on the offload
    /// condvar, which the kick never reaches.
    #[test]
    fn test_park_door_outstanding_inbox_work_parks_on_the_inbox() {
        let handoff = ParkSignals {
            inbox_work: true,
            ..QUIET
        };
        assert_eq!(handoff.door(), ParkDoor::Inbox);
        assert_eq!(handoff.idle_tick(), MAX_PARK);
        let with_offload = ParkSignals {
            offload: true,
            ..handoff
        };
        assert_eq!(with_offload.door(), ParkDoor::Inbox, "the inbox wins");
    }

    /// A task parked on a primitive makes the thread's idle park wait on its
    /// inbox, where the release posts its wake — not on the poll tick, which
    /// would hold the wake back for as long as the tick.
    #[test]
    fn test_park_door_a_task_parked_on_a_primitive_parks_on_the_inbox() {
        use crate::carrier::{axle_await, axle_task_spawn, run_step};
        use crate::wait::TaskLatch;

        static LATCH: TaskLatch = TaskLatch::new(1);

        extern "C" fn waits(_arg: *mut u8) -> i64 {
            i64::from(LATCH.wait().is_ok())
        }

        // SAFETY: the entry reads only the `'static` above and ignores its argument.
        let waiter = unsafe { axle_task_spawn(waits, core::ptr::null_mut()) };
        while run_step() {}
        assert_eq!(ParkSignals::read().door(), ParkDoor::Inbox);
        LATCH.count_down();
        // SAFETY: `waiter` was minted above on this thread.
        assert_eq!(unsafe { axle_await(waiter) }, 1);
        assert_ne!(
            ParkSignals::read().door(),
            ParkDoor::Inbox,
            "the wait's count outlived the wait"
        );
    }

    /// An armed fd parks on the event queue whatever else is pending; a thread
    /// nothing can notify sleeps the poll tick.
    #[test]
    fn test_park_door_armed_io_wins_and_a_quiet_thread_ticks() {
        let armed = ParkSignals {
            io_armed: true,
            inbox_work: true,
            ..QUIET
        };
        assert_eq!(armed.door(), ParkDoor::EventQueue);
        assert_eq!(QUIET.door(), ParkDoor::PollTick);
        assert_eq!(QUIET.idle_tick(), THREAD_POLL_TICK);
        let offload = ParkSignals {
            offload: true,
            ..QUIET
        };
        assert_eq!(offload.door(), ParkDoor::OffloadCompletion);
        let carrier = ParkSignals {
            takes_work: true,
            ..QUIET
        };
        assert_eq!(
            carrier.door(),
            ParkDoor::Inbox,
            "a publish nudges the inbox"
        );
    }
}

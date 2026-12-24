//! One door for everything a carrier is woken for: its per-thread inbox.
//!
//! A handoff's worker finishing ([`crate::blocker`]), a peer posting the result
//! of a task it ran on this carrier's behalf ([`crate::loan`]), a peer holding a
//! primitive a **borrowed** task parked on and owing that task a wake, a publish
//! that picked this carrier, a release a frame of this thread waits on, an OS
//! thread it filed announcing its end — each arrives here, and an idle carrier
//! parks here and nowhere else. The carrier that settles, or wakes, is always
//! the one that holds the row; [`crate::carrier_registry`] is what tells a peer
//! which inbox that is.
//!
//! # Below everything that posts and everything that drains
//!
//! The inbox is a queue and a park, and it names none of its users: the worker
//! pool, the loan round, the registry, the thread world and the carrier all
//! reach it, and it reaches only the locks, the sleep and the event-queue
//! notifier it parks on. The drains that turn what arrived into table rows are
//! the carrier's, and the route that finds a peer's inbox is the registry's.
//!
//! - [`mailbox`] — [`CarrierInbox`]: the queues, the counters, the producers'
//!   and the carrier's doors on them.
//! - [`slot`] — this thread's one inbox, and the adopt door a spawned carrier
//!   takes.
//! - [`notifier_wait`] — the two waits on a [`CarrierInbox`], on its condvar and
//!   through the event queue's notifier.
//! - [`messages`] — what a peer posts beside a bare handle ([`Loan`]).
//! - [`park`] — what a thread asks of its own inbox before it parks, and the
//!   parks a post ends.

mod mailbox;
mod messages;
mod notifier_wait;
mod park;
mod slot;

pub(crate) use mailbox::{CarrierInbox, Waiting};
pub(crate) use messages::Loan;
pub(crate) use park::{
    has_outstanding, park_in_reactor, park_on_inbox, park_on_inbox_until, take_posted,
};
pub(crate) use slot::{current_inbox, install, teardown, with_existing_inbox};

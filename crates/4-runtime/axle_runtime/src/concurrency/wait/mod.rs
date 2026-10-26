//! Waiting on a primitive without holding the thread: the one mechanism every
//! blocking primitive of this runtime is built on.
//!
//! A carrier runs many tasks on one thread, so a wait that blocks the thread —
//! an OS mutex, a condition variable — stops every task sharing it, the one that
//! would end the wait included. A wait here is therefore two things, chosen by
//! the frame that makes it, exactly as `await` is:
//!
//! * **a task** registers its handle on the primitive's [`WaitList`] and parks;
//!   the release that can satisfy it wakes the handle, and the task re-tests on
//!   resume. A wake is a permission to look, never a transfer.
//! * **a plain frame** — `main`, a `Thread::run` body — has no stack to park, so
//!   it drives this thread's loop between two tests of the predicate, which is
//!   what lets a task of its own carrier make the progress it waits for.
//!
//! Every wait looks once before it builds a waiter, so a primitive that answers
//! at once costs one critical section. A lock whose holder runs on another
//! thread is also looked at a few more times, with growing pauses, before the
//! waiter parks ([`wait_until_spinning`]): such a section usually ends sooner
//! than a park and a cross-thread wake would.
//!
//! The identity a primitive records as its holder follows the same split —
//! [`Holder::current`]: a task is its handle, a plain frame its thread. Keying
//! ownership on the thread alone would make two tasks of one carrier the same
//! owner, so the second would walk into a critical section the first is parked
//! in.
//!
//! Entry: a primitive's state behind one [`Mutex`](crate::sync::Mutex), and a
//! `poll` that answers from it. Exit: the value `poll` produced once it was
//! ready, with this waiter no longer on the list.

mod closed;
mod drive;
mod holder;
mod latch;
mod list;
mod lock;
mod rwlock;
mod semaphore;
mod sleep;

#[cfg(test)]
mod tests;

pub use closed::Closed;
pub use latch::TaskLatch;
pub use lock::{NotHeld, TaskLock};
pub use rwlock::TaskRwLock;
pub use semaphore::TaskSemaphore;

// The machinery the primitives are built from, not a surface a caller holds.
pub(crate) use drive::{wait_until, wait_until_deadline, wait_until_spinning, Poll};
pub(crate) use holder::Holder;
pub(crate) use list::{wake, wake_all, WaitList, Waiter};
pub(crate) use sleep::sleep_in_task;

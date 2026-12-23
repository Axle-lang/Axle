//! The door a task hands a blocking foreign call through.
//!
//! A blocking call — a `read` on a regular file, a synchronous network round
//! trip, anything with no readiness fd a `poll(2)` could subscribe to — cannot
//! run on a carrier: it would park the whole thread, and with it every task
//! sharing that thread. So the call is handed to the runtime's worker pool
//! ([`crate::coro::offload`]), the submitting task parks, and the carrier keeps
//! running its other tasks until the work is done.
//!
//! # The door
//!
//! [`hand_off_blocking`] is what a native of the runtime's own archives reaches
//! with its values already in hand, and it answers them back by value — or by
//! no value at all, when the call raised — rather than widened into a handle.
//! It submits through `submit` and parks like any other wait on a handle.
//!
//! # Who touches the task table
//!
//! **Only the carrier that filed the row.** A worker runs a closure and
//! publishes an outcome; it never reaches into a task table, never names a
//! handle it was not given, and never wakes a task. What it does instead is
//! push the handle onto the submitting carrier's inbox ([`crate::inbox`]) — the
//! one thing the two threads share — and that carrier's own drain turns each
//! kick into a settled row. The table is thread-local, so this is not a style:
//! a worker writing to it would be writing to its own, and the submitting
//! task's row would never move.
//!
//! # The thread that is not a task
//!
//! A carrier is not always running a task: a synchronous `main` drives the loop
//! from its own frame. Such a thread asks the same question of the same place —
//! [`crate::carrier::axle_await`] parks a task and drives a frame — so the door
//! decides one thing only: whether the call may be made **in place**, which it
//! may when this thread has nothing else filed. An empty table is what makes
//! "nothing to starve" a fact rather than an assumption, and a `main` that has
//! spawned is exactly the case where it is not — the task it filed is the one a
//! call in place strands, so that thread drives instead.
//!
//! # The round
//!
//! `submit` files a [`TaskEntry::Handoff`](crate::task_table::TaskEntry) on the
//! submitting thread before its caller parks, hands the job to the pool, and
//! returns the handle. The carrier's handoff drain runs in a step
//! ([`crate::carrier::run_step`]) that finds something posted
//! ([`crate::inbox::take_posted`]): it drains this carrier's inbox and, per
//! kicked handle, reads the outcome its worker published and files it through
//! [`TaskTable::insert_settled`](crate::task_table::TaskTable) — the same
//! single-acquisition settle the IO round uses, and the same call that runs
//! `wake_waiters`, so the parked task is made runnable by the settle itself.
//!
//! Nothing below the door names it: the inbox, the pool and the carrier's loop
//! are what it is built on.

mod call;
mod handoff;

#[cfg(test)]
mod call_tests;
#[cfg(test)]
mod tests;

pub use call::{BlockingCall, FutureWord};
pub use handoff::hand_off_blocking;

//! What a Rust test binary that drives the runtime needs and a compiled program
//! never does.
//!
//! A thread that makes the first frame-level spawn boots the carrier pool and
//! becomes carrier 0. In a compiled program that thread is `main`, which outlives
//! every task it lends. In a test binary it is whichever libtest worker ran first,
//! which ends with its test and takes with it the tasks another test parked in its
//! table, so the wake-up for them is posted to the inbox of a thread that no
//! longer exists. [`stay_outside_the_pool`] gives such a thread the standing a
//! `Thread::run` body has: a thread outside the pool, never carrier 0.
//!
//! Entry: the first statement of a test, before it spawns. Exit: the calling
//! thread lends what it spawns and is bound to no carrier row.

/// Mark the calling thread as one that must not become carrier 0.
pub fn stay_outside_the_pool() {
    crate::carrier_registry::mark_worker_thread();
}

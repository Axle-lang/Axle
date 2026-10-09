//! The locks this runtime is built on — a mutex, a reader/writer lock and a
//! condition variable, taken straight from the operating system.
//!
//! Entry: every type here is `const`-constructible, so a registry that must
//! outlive any one call can be a plain `static`. Exit: locking is total — no
//! poisoning, no `Result`, and no re-entrance. A lock is released by the
//! thread that took it.
//!
//! **Why the runtime owns these rather than borrowing them.** A general
//! locking crate builds its own parking lot, and that parking lot needs a
//! first-use gate; the gate is a `Once`, and a `Once` is an undefined `std`
//! symbol in the object that carries this crate's `extern "C"` entry points.
//! The linker follows such an edge into `std` in **every** program the
//! compiler produces, including one whose `main` is `return 0` — the same
//! mechanism [`crate::os_time`] and [`crate::lazy_slot`] exist for. Locks
//! built on the platform's own primitives need no gate at all: their
//! initialised state is a constant.
//!
//! **The platform lives in the two `sys` seams** and nowhere else — the shape
//! [`crate::os_thread`] and [`crate::os_time`] already follow, so
//! `check_platform_cross.sh` can hold the line. Each seam supplies the same
//! three raw locks; everything above them is one implementation.
//!
//! What each of them is for:
//!
//! - [`Mutex`] — the offload pool's job queue, a spawned thread's outcome
//!   slot, and the state behind every task-aware primitive of
//!   [`crate::wait`], which park a task where these would park a thread.
//! - [`RwLock`] — the exception-class registry: written once per class as a
//!   program starts, read on every native throw thereafter.
//! - [`Condvar`] — the offload pool's two parks, one for a worker waiting on
//!   work and one for the event loop waiting on a completion.
//! - [`oneshot`] — one value handed from a thread to the thread waiting for it
//!   under a deadline: the resolver `std/net` bounds a lookup with.
//! - [`PublishOnce`] — a process-wide value built on first demand and read
//!   without a lock after: the carrier pool and the offload pool.

#[cfg(windows)]
#[path = "platform/windows.rs"]
mod sys;

#[cfg(all(unix, not(windows)))]
#[path = "platform/unix.rs"]
mod sys;

// A target with neither seam reaches this, and the message names the file to
// add rather than leaving a link-time mystery. Locks are not optional here:
// the offload pool and the exception registry are built on them.
#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime: sync has no lock primitives for this target — add a `platform/*.rs` seam beside the windows and unix ones"
);

#[path = "primitives/condvar.rs"]
mod condvar;
#[path = "primitives/mutex.rs"]
mod mutex;
#[path = "primitives/oneshot.rs"]
mod oneshot;
#[path = "primitives/publish_once.rs"]
mod publish_once;
#[path = "primitives/rwlock.rs"]
mod rwlock;
#[path = "platform/thread_id.rs"]
mod thread_id;

pub use condvar::Condvar;
pub use mutex::{Mutex, RawMutex};
pub use oneshot::{oneshot, OneshotReceiver, OneshotSender};
pub(crate) use publish_once::PublishOnce;
pub use rwlock::RwLock;
pub(crate) use thread_id::current_tid;

//! Coroutine runtime — the event loop.
//!
//! ## Surface
//!
//! ```text
//!   axle_coro_create(resume, frame, size, drops, n,
//!                     result_kind, result_dtor)      -> i64  register a machine
//!   axle_coro_start(handle)                -> void  run the first segment now
//!   axle_coro_await(handle)                -> i64   wait until done
//!   axle_coro_is_done(handle)            -> bool  non-driving readiness peek
//!   axle_deadline(ms)                    -> i64   the instant a wait ends at
//!   axle_coro_is_done_by(handle, deadline) -> bool  the peek, or time is up
//!   axle_coro_wait_until(handle, deadline) -> bool  wait with a deadline
//!   axle_coro_cancel(handle)             -> void  drop an unfinished future
//!   axle_timer_create(ms)                  -> i64   a Future<void> timer
//! ```
//!
//! ## The scheduler
//!
//! The coroutine round is a phase of the thread's cooperative **event loop**:
//! every registered coroutine is resumed round-robin, each running to its next
//! suspension point (the codegen re-entry guard yields a machine whose
//! dependency is still pending), so N machines interleave on ONE thread. A
//! finished machine becomes a `Done` entry; when a full round makes no
//! progress the loop parks to the nearest timer deadline. A frame with no task
//! to park drives that loop while it waits; a task parks, and the carrier frame
//! below it drives — the choice `crate::carrier`'s waits make, over the
//! question [`consume`] asks of a handle.
//!
//! Frame ownership transfers to the task table at `create`; freed exactly once
//! (completion, exception, or cancel). On every such path the frame's drop
//! slots are released first, through the codegen descriptor passed to
//! `axle_coro_create`, so an owned payload parked in a machine's frame is
//! never leaked.
//!
//! ## Sub-modules
//!
//! | Module | Contents |
//! |---|---|
//! | [`create`] | `axle_coro_create`, `axle_timer_create`, `axle_deadline`, `is_settled`, the re-entry guards `axle_coro_is_done` / `axle_coro_is_done_by` |
//! | [`holder`] | `Holder`, who a lock is taken by: a task, a spawned coroutine or a plain frame |
//! | [`types`] | `CoroTask`, `ResultDrop`, `SlotDrop`, `THREAD_POLL_TICK`; re-exports `StashedException` and `RESUMING`/`PARK_DEP` from below |
//! | [`future_word`] | `FutureWord`, the word a native's future settles with and its release when nobody takes it |
//! | [`io`] | `IoPollable`, `PollInterest`, `RawSocketHandle`, `register_io*` |
//! | [`offload`] | `OffloadOutcome`, `register_offload`, the elastic worker pool |
//! | [`primitive_wait`] | `register_wait`, the row a machine waits on a primitive through |
//! | [`consume`] | `try_consume`, `consume_or_raise`, `axle_coro_cancel` (the waits `axle_coro_await` / `axle_coro_wait_until` are the carrier's) |
//! | [`join`] | `axle_join_begin` / `_step` / `_count` / `_results` / `_finish` — the `Future::all` suspending collector |

pub(crate) mod consume;
pub(crate) mod create;
mod future_word;
mod holder;
pub(crate) mod io;
pub(crate) mod join;
pub(crate) mod offload;
pub(crate) mod primitive_wait;
pub(crate) mod types;

// ── Public re-exports (stdlib + tests reach these on the `coro::` path) ──

pub use future_word::FutureWord;
pub(crate) use holder::Holder;
pub use io::{register_io, register_io_eager, IoPollable, PollInterest, RawSocketHandle};
/// Runtime-internal: `crate::task_table::TaskEntry::Offload` names it from
/// outside `coro`.
pub(crate) use offload::OffloadSlot;
pub use offload::{has_pending, pool_is_started, register_offload, OffloadOutcome};
pub use primitive_wait::{register_join, register_wait};
pub use types::ResultDrop;
pub(crate) use types::{CoroTask, StashedException, PARK_DEP, RESUMING, THREAD_POLL_TICK};

/// Re-export from the scheduler so the stdlib reaches it on `coro::register_ready`.
pub use crate::coro_scheduler::register_ready;

// ── Readiness peek and timer (extern "C" — linked by codegen) ──
#[cfg(test)]
pub(crate) use create::axle_coro_is_done;
pub use create::{axle_deadline, axle_timer_create};
pub(crate) use create::{is_resuming, is_settled, yield_on};

#[cfg(test)]
mod deadline_tests;
#[cfg(test)]
mod primitive_wait_tests;
#[cfg(test)]
mod task_wait_tests;
#[cfg(test)]
mod tests;

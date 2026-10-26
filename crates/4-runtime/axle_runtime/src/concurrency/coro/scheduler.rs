//! The event loop's engine room — IO advancement and the idle park.
//! [`crate::coro`] owns the `extern "C"` surface and the consume protocol, and
//! the coroutine resume round lives in [`crate::coro_round`], which drives this
//! module's [`advance_io_round`] and settle helpers. Readiness comes from the
//! persistent [`crate::io_poller`] (epoll / kqueue / event ports / IOCP): a park
//! wakes on the exact fds that fired, and [`advance_io_round`] attempts only
//! those — O(ready), never a rescan of every pending fd.
//!
//! | Module | Responsibility |
//! |---|---|
//! | `reactor_advance` | attempt the ready futures, file their outcomes, settle orphans |
//! | `capture` | turn an attempt, a value or a pending raise into a `Done` entry |
//! | `registration` | file a future that is already complete |
//! | `look_budget` | the non-blocking reactor look every few busy steps |
//! | `idle_park` | where and for how long a carrier blocks |
//! | `messages` | the wording of the IO raises |
//!
//! This file is wiring only.

#[path = "scheduler/capture.rs"]
mod capture;
#[path = "idle_park.rs"]
mod idle_park;
#[path = "scheduler/look_budget.rs"]
mod look_budget;
#[path = "scheduler/messages.rs"]
mod messages;
#[path = "scheduler/reactor_advance.rs"]
mod reactor_advance;
#[path = "scheduler/registration.rs"]
mod registration;

pub(crate) use capture::{capture_pending, settle_io, settle_value};
pub(crate) use idle_park::{park_idle, park_idle_until};
pub(crate) use look_budget::look_at_reactor_on_budget;
#[cfg(test)]
pub(crate) use look_budget::STEPS_BETWEEN_REACTOR_LOOKS;
pub(crate) use messages::UNWATCHABLE_SOCKET_MESSAGE;
pub(crate) use reactor_advance::{advance_io_round, settle_orphaned_io, teardown};
pub use registration::register_ready;

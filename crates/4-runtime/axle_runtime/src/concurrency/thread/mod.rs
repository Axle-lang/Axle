//! Thread-based concurrency runtime.
//!
//! The OS-thread backing behind `Thread::run`. The coroutine backing lives in
//! [`crate::coro`] and files into the same registry, which is what lets one
//! handle type carry both.
//!
//! ## Surface
//!
//! The `extern "C"` symbols the codegen talks to, and the stdlib's one entry:
//!
//! ```text
//!   axle_thread_spawn(fn_ptr, arg_ptr, reclaim_ptr)  -> i64 handle   Thread::run
//!   axle_thread_create(fn_ptr, arg_ptr, reclaim_ptr) -> i64 handle   Thread::create
//!   axle_task_is_alive(handle)                       -> bool
//!   axle_spawn_args_alloc(size) / axle_spawn_args_free(ptr, size)
//!
//!   axle_thread_await(handle)                        -> i64 value    Thread.join (stdlib)
//!   start_created_thread(handle)                                     Thread.run  (stdlib)
//!   give_up_thread(handle)                       end of a handle nobody joined   (stdlib)
//! ```
//!
//! The three below the blank line are reached from the stdlib's `Thread`
//! natives as Rust calls, not by codegen.
//!
//! The thunk signature is uniformly `extern "C" fn(*mut u8) -> i64`;
//! zero-arg callees receive a null `arg_ptr` and ignore it, multi-arg
//! callees see a pointer to a heap-allocated args struct which the
//! thunk unpacks, passes to the target, then frees. Return-type
//! adaptation happens on both sides via primitive casts — `bool` /
//! `i32` sign-extend into i64 before the run and truncate after the
//! join; `void` returns 0 and the caller discards.
//!
//! A `TaskEntry::Thread` per task is filed in this thread's registry under a
//! monotonic `i64` id. `axle_thread_await` removes the entry and `.join()`s; a
//! second call, a foreign handle, or a handle of another kind all raise
//! `IllegalStateException`. The wrong-verb arm leaves the entry in place,
//! because a failed consumption has not consumed.
//!
//! A `throw` inside the spawned function propagates to the joiner: the
//! worker captures its pending raise into a `Send` `StashedException`
//! ([`crate::coro_scheduler::capture_pending`]) and `axle_thread_await`
//! re-stashes it into the joiner's exception slot, where the join site's
//! post-call poll routes it to the enclosing `catch` — the same single
//! channel coroutines use. A Rust-level panic in the worker is distinct:
//! [`ThreadHandle::join`](crate::thread_finish::ThreadHandle::join) answers `Err(Panicked)` and
//! `axle_thread_await` raises it as an `IllegalStateException` at the join.

mod wake;
/// A wake reaches every primitive a task can park on, so it is published from
/// this module rather than from the routing that decides where it goes.
pub(crate) use wake::wake_task_homed;

mod give_up;
mod os_pair;
mod tasks;

#[cfg(test)]
mod tests;

pub use give_up::give_up_thread;
pub use os_pair::{axle_task_is_alive, axle_thread_await, start_created_thread};
/// The OS-thread door is reached from Rust only by the tests; codegen
/// links it by symbol.
#[cfg(test)]
pub(crate) use os_pair::{axle_thread_create, axle_thread_spawn};
pub(crate) use tasks::{
    file_into_tasks, holds_unsettled_rows, release_abandoned, teardown, with_existing_tasks,
    with_tasks,
};

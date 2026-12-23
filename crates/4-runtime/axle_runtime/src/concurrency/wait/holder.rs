//! The identity a primitive records as its holder, or queues as a waiter.

use crate::resume_cells::{NOT_RESUMING, RESUMING};
use crate::sync::current_tid;
use crate::task::tcb::current_task_handle;

/// Who holds a primitive, or waits for it: the coroutine being resumed, the
/// running task, or — outside both — the thread's own frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holder {
    /// A task, by the handle it was spawned under.
    Task(i64),
    /// A coroutine, by its handle, whatever frame resumes it.
    ///
    /// Two coroutines of one thread interleave at every wait, so a lock one of
    /// them takes (`tryLock`, which does not wait) and keeps across an `await`
    /// must refuse the other. Read as their thread, both would be one owner.
    Coro(i64),
    /// A frame that is nobody's task or coroutine, by its thread.
    Frame(u64),
}

impl Holder {
    /// The holder the calling frame is.
    ///
    /// The coroutine comes first: one whose first segment runs at its call site
    /// runs on the caller's stack, a task's included, and what it takes is its
    /// own. A task switch clears [`RESUMING`] for the task it enters, so a task
    /// is never read as the coroutine that started it.
    pub fn current() -> Holder {
        match RESUMING.with(|resuming| resuming.get()) {
            NOT_RESUMING => match current_task_handle() {
                Some(handle) => Holder::Task(handle),
                None => Holder::Frame(current_tid()),
            },
            coroutine => Holder::Coro(coroutine),
        }
    }
}

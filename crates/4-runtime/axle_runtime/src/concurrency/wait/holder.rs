//! The identity a primitive records as its holder, or queues as a waiter.

use crate::sync::current_tid;
use crate::task::tcb::current_task_handle;

/// Who holds a primitive, or waits for it: the running task, or — outside any
/// task — the thread's own frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holder {
    /// A task, by the handle it was spawned under.
    Task(i64),
    /// A frame that is nobody's task, by its thread.
    ///
    /// A coroutine resumed on the thread is this same holder: it never reaches
    /// a primitive, because every one is declared `@wait(parks)` and entering
    /// `synchronized` is refused alike in an `async fn` (E0767), so two
    /// machines of one thread never contend as one owner.
    Frame(u64),
}

impl Holder {
    /// The holder the calling frame is.
    pub fn current() -> Holder {
        match current_task_handle() {
            Some(handle) => Holder::Task(handle),
            None => Holder::Frame(current_tid()),
        }
    }
}

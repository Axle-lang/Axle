//! The identity a primitive records as its holder, or queues as a waiter.

use core::cell::RefCell;
use std::collections::HashMap;

use crate::hash::FxBuildHasher;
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

thread_local! {
    /// How many primitives each coroutine of this thread holds, by handle; a
    /// coroutine holding none has no entry.
    ///
    /// Read by the cancel doors: a coroutine that holds a lock is given up on
    /// rather than torn down, or the lock would stay held by nobody alive. A
    /// coroutine never leaves the thread it runs on, so a thread's count is the
    /// whole of it.
    static COROUTINE_HOLDS: RefCell<HashMap<i64, u32, FxBuildHasher>> =
        const { RefCell::new(HashMap::with_hasher(FxBuildHasher::new())) };
}

/// Whether the coroutine `handle` of this thread holds a primitive.
pub(crate) fn coroutine_holds_a_primitive(handle: i64) -> bool {
    COROUTINE_HOLDS.with(|holds| holds.borrow().contains_key(&handle))
}

/// Drop the count of a coroutine that finished. A machine that ends holding a
/// lock leaves it held by nobody alive, which no count repairs; the entry would
/// only outlive its handle, and grow the map by one per such machine.
pub(crate) fn forget_coroutine_holds(handle: i64) {
    COROUTINE_HOLDS.with(|holds| holds.borrow_mut().remove(&handle));
}

impl Holder {
    /// Note that this holder took a hold it did not have on one primitive: a
    /// lock it now owns, a read or a write hold. A re-entry is not one.
    pub(crate) fn took_hold(self) {
        match self {
            Holder::Coro(handle) => COROUTINE_HOLDS.with(|holds| {
                let mut holds = holds.borrow_mut();
                let count = holds.entry(handle).or_insert(0);
                *count = count.saturating_add(1);
            }),
            Holder::Task(_) | Holder::Frame(_) => {}
        }
    }

    /// Note that this holder let go of its last hold on one primitive.
    pub(crate) fn let_go(self) {
        match self {
            Holder::Coro(handle) => COROUTINE_HOLDS.with(|holds| {
                let mut holds = holds.borrow_mut();
                if let Some(count) = holds.get_mut(&handle) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        holds.remove(&handle);
                    }
                }
            }),
            Holder::Task(_) | Holder::Frame(_) => {}
        }
    }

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

//! The end of a `Thread` handle nobody joined.
//!
//! ```text
//!  Thread::run    ─► row in the table ──┬─ join() ──────► result taken, row gone
//!                                       └─ give_up ─────► row gone, the thread runs on
//!  Thread::create ─► unstarted thread ──┬─ run() ───────► a row, as above
//!                                       └─ give_up ─────► its arguments are released
//! ```
//!
//! Entry: a handle its last owner lets go of. Exit: this thread's table holds nothing
//! under it. A handle already joined, or filed by another thread, names nothing here and
//! asks for nothing.

use crate::task_table::GivenUpThread;

use super::with_tasks;

/// Let go of the thread `handle` names without waiting for it: a started one runs on
/// detached, one that never started gives its arguments back.
///
/// The table is released first, since a destructor of an argument may enter the runtime.
pub fn give_up_thread(handle: i64) {
    match with_tasks(|tasks| tasks.give_up_thread(handle)).flatten() {
        // Dropping the platform handle detaches the thread.
        Some(GivenUpThread::Started(thread)) => drop(thread),
        Some(GivenUpThread::Unstarted(thread)) => {
            thread.reclaim.release(thread.arg as *mut u8);
        }
        None => {}
    }
}

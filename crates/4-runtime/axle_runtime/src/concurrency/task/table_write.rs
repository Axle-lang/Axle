//! The mutating surface of [`TaskTable`]: every door that writes the map and
//! keeps its indices in step.
//!
//! A door here is either an insert that may make something runnable — which
//! queues it on the index of its own kind — or a removal that must wake
//! whatever parked on the row. The rule is the one the parent module states:
//! push on every transition that could make something live, never rely on
//! precise removal.

use super::{AbandonedOutcome, RunnableCoro, TaskEntry, TaskTable, UnstartedThread};
use crate::coro::types::ResultDrop;
use crate::coro::{CoroTask, IoPollable, StashedException};
use crate::os_time::Monotonic;
use crate::task::tcb::TaskControlBlock;

/// What a wake did in the table that received it.
///
/// Three states rather than a flag: `Applied` ends here, `HeldElsewhere` is the
/// marker of a task a peer is running, and `Absent` is a handle this table has
/// no row for at all. The last two both end in a post to the inbox the waiter
/// named, and stay apart because they say different things about the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WakeOutcome {
    /// The row was here and the task is now on this table's queue.
    Applied,
    /// The row is here and it is the marker of a task a peer carrier is
    /// running: the block to make runnable is not this table's to queue.
    HeldElsewhere,
    /// No row of this table names the handle.
    Absent,
}

impl TaskTable {
    /// `&mut TaskEntry` for an existing handle — callers that flip the
    /// `running` flag in place. Adding a *new* entry must use a typed
    /// `insert_*` so the indices stay complete.
    pub(crate) fn get_mut(&mut self, handle: &i64) -> Option<&mut TaskEntry> {
        self.map.get_mut(handle)
    }

    /// Register a fresh, runnable coroutine.
    pub(crate) fn insert_coro(&mut self, handle: i64, task: CoroTask) {
        self.map.insert(handle, TaskEntry::Coro(task));
        self.runnable.push_back(handle);
    }

    /// Register a fresh, runnable stackful task.
    pub(crate) fn insert_stackful(&mut self, handle: i64, block: Box<TaskControlBlock>) {
        self.map.insert(handle, TaskEntry::Stackful(block));
        self.runnable_stackful.push_back(handle);
    }

    /// Replace `handle`'s row with the marker that says a peer carrier is
    /// running it — the transition [`crate::loan::lend`] makes as it hands the
    /// block to the injector.
    ///
    /// Nothing is queued, because there is nothing here to run: the block left
    /// with the caller.
    pub(crate) fn mark_on_loan(&mut self, handle: i64) {
        self.map.insert(handle, TaskEntry::OnLoan);
    }

    /// Take the next stackful task whose block is still here, marking nothing
    /// in place — the block leaves the table.
    ///
    /// The carrier owns the block while its task runs, since the task takes a
    /// `&mut` over this table that would cover the suspended switch context;
    /// [`TaskTable::park_stackful`] or a completion puts it back.
    ///
    /// A queued id whose entry is not a block — a result, or the
    /// [`crate::task_table::TaskEntry::OnLoan`] marker — is stale: skipped, and
    /// its entry left for whoever reads it.
    pub(crate) fn take_stackful(&mut self) -> Option<Box<TaskControlBlock>> {
        while let Some(id) = self.runnable_stackful.pop_front() {
            if matches!(self.map.get(&id), Some(TaskEntry::Stackful(_))) {
                if let Some(TaskEntry::Stackful(block)) = self.map.remove(&id) {
                    return Some(block);
                }
            }
        }
        None
    }

    /// Put a suspended task back and record what will wake it.
    ///
    /// `true` when the task now waits, `false` when it stayed runnable because
    /// its dependency already has an answer — settled, or absent, which the
    /// re-check turns into a raise. That is what lets the carrier tell "made
    /// progress" from "nothing can move until something else runs".
    ///
    /// A dependency that settles through `insert_done` records the edge; one
    /// that settles without writing this table — a timer, an offload, a thread
    /// — is owed a wake by `wake_due` instead of a re-check every step.
    pub(crate) fn park_stackful(
        &mut self,
        handle: i64,
        block: Box<TaskControlBlock>,
        dep: i64,
    ) -> bool {
        self.map.insert(handle, TaskEntry::Stackful(block));
        match self.map.get(&dep) {
            Some(TaskEntry::Coro(_))
            | Some(TaskEntry::Io(_))
            | Some(TaskEntry::Stackful(_))
            | Some(TaskEntry::Handoff { .. })
            | Some(TaskEntry::OnLoan) => {
                self.waiters.entry(dep).or_default().push(handle);
                true
            }
            // The edge as well as the deadline: a timer cancelled before it
            // fires is removed, and the removal is what wakes the task to find
            // it gone.
            Some(TaskEntry::Timer { deadline }) => {
                let deadline = *deadline;
                self.waiters.entry(dep).or_default().push(handle);
                self.wake_at(deadline, handle);
                true
            }
            Some(TaskEntry::Thread(_)) | Some(TaskEntry::Offload(_)) => {
                self.wake_when_settled(dep, handle);
                true
            }
            Some(TaskEntry::Done { .. }) | None => {
                self.runnable_stackful.push_back(handle);
                false
            }
        }
    }

    /// File a suspended task back, waiting on something this table holds no row
    /// for.
    ///
    /// Nothing is queued: the primitive holding the waiter (a channel, say)
    /// makes the task runnable by [`TaskTable::wake_handle`].
    pub(crate) fn park_waiting(&mut self, handle: i64, block: Box<TaskControlBlock>) {
        self.map.insert(handle, TaskEntry::Stackful(block));
    }

    /// Register a pending IO task. Its fd is armed on the
    /// [`crate::io_poller`] by the caller (`register_io` / the reactor's
    /// re-arm), which is what the driver's park waits on.
    pub(crate) fn insert_io(&mut self, handle: i64, io: Box<dyn IoPollable>) {
        self.map.insert(handle, TaskEntry::Io(io));
    }

    /// Take the pending IO task `handle` out of the table for an attempt made
    /// with the borrow released (a non-`Io` or absent entry yields `None`).
    /// The reactor reinserts it via [`insert_settled`] once attempted.
    pub(crate) fn remove_io(&mut self, handle: i64) -> Option<Box<dyn IoPollable>> {
        if matches!(self.map.get(&handle), Some(TaskEntry::Io(_))) {
            if let Some(TaskEntry::Io(io)) = self.map.remove(&handle) {
                return Some(io);
            }
        }
        None
    }

    /// Register a timer task awaited at `deadline`.
    pub(crate) fn insert_timer(&mut self, handle: i64, deadline: Monotonic) {
        self.map.insert(handle, TaskEntry::Timer { deadline });
        self.timers.entry(deadline).or_default().push(handle);
    }

    /// Register an entry with no scheduling index (OS thread / offload —
    /// driven by `is_finished`, not the loop's rounds).
    pub(crate) fn insert_plain(&mut self, handle: i64, entry: TaskEntry) {
        self.map.insert(handle, entry);
    }

    /// File a thread `Thread::create` prepared, until its `run()`.
    pub(crate) fn insert_unstarted_thread(&mut self, handle: i64, thread: UnstartedThread) {
        self.unstarted_threads.insert(handle, thread);
    }

    /// Take the thread prepared under `handle`, which is starting — `None` when
    /// it was started already or the handle names no created thread.
    pub(crate) fn take_unstarted_thread(&mut self, handle: i64) -> Option<UnstartedThread> {
        self.unstarted_threads.remove(&handle)
    }

    /// Whether `handle` names a thread created and not started yet.
    pub(crate) fn has_unstarted_thread(&self, handle: i64) -> bool {
        self.unstarted_threads.contains_key(&handle)
    }

    /// Insert the outcome of an IO attempt: a finished op becomes `Done`
    /// (waking its waiters), an unfinished one re-registers as pending
    /// `Io`. The single reinsert path for `advance_io_round` and the eager
    /// fast path.
    pub(crate) fn insert_settled(&mut self, handle: i64, entry: TaskEntry) {
        match entry {
            TaskEntry::Io(io) => self.insert_io(handle, io),
            done => {
                self.map.insert(handle, done);
                self.wake_waiters(handle);
            }
        }
    }

    /// Replace `handle` with a completed `Done`, waking every coroutine
    /// parked on it — or, for a task its awaiter abandoned, hand the outcome
    /// to the release that nobody consuming it leaves owed.
    pub(crate) fn insert_done(
        &mut self,
        handle: i64,
        result: i64,
        exception: Option<StashedException>,
        result_drop: ResultDrop,
    ) {
        if self.is_abandoned(handle) {
            let outcome = AbandonedOutcome {
                result,
                exception,
                result_drop,
            };
            self.release_later(handle, outcome);
            return;
        }
        self.map.insert(
            handle,
            TaskEntry::Done {
                result,
                exception,
                result_drop,
            },
        );
        self.wake_waiters(handle);
    }

    /// Remove `handle` (consumed / cancelled), waking anything parked on it
    /// so a vanished blocker can never strand a waiter.
    ///
    /// A timer leaves its deadline index too. The idle park prunes that index
    /// only when it reads it, and a timer consumed without a park — an expired
    /// `sleep(0)` awaited in a loop — would otherwise stay there for good.
    pub(crate) fn remove(&mut self, handle: &i64) -> Option<TaskEntry> {
        let entry = self.map.remove(handle);
        if let Some(TaskEntry::Timer { deadline }) = &entry {
            self.forget_timer(*deadline, *handle);
        }
        self.wake_waiters(*handle);
        entry
    }

    /// Drop `handle` from the timer index's bucket at `deadline`, and the bucket
    /// with it once empty.
    fn forget_timer(&mut self, deadline: Monotonic, handle: i64) {
        if let Some(bucket) = self.timers.get_mut(&deadline) {
            bucket.retain(|h| *h != handle);
            if bucket.is_empty() {
                self.timers.remove(&deadline);
            }
        }
    }

    /// Park coroutine `coro` on dependency `dep`. A `Coro`/`Io`/`Stackful` dep
    /// parks it (recorded as a waiter, skipped until the dep resolves); a
    /// passively-ready dep (timer / thread / offload — no mutation marks it
    /// done) keeps it runnable so it re-checks each round. Returns the
    /// `blocked_on` to stamp on the `CoroTask`.
    pub(crate) fn park(&mut self, coro: i64, dep: i64) -> Option<i64> {
        match self.map.get(&dep) {
            Some(TaskEntry::Coro(_))
            | Some(TaskEntry::Io(_))
            | Some(TaskEntry::Stackful(_))
            | Some(TaskEntry::Handoff { .. })
            | Some(TaskEntry::OnLoan) => {
                self.waiters.entry(dep).or_default().push(coro);
                Some(dep)
            }
            // Passive, already-resolved, or absent: stay runnable and re-check.
            Some(TaskEntry::Thread(_))
            | Some(TaskEntry::Done { .. })
            | Some(TaskEntry::Timer { .. })
            | Some(TaskEntry::Offload(_))
            | None => {
                self.runnable.push_back(coro);
                None
            }
        }
    }

    /// A coroutine that advanced its state but did not finish is runnable
    /// again (to reach its next suspension point).
    pub(crate) fn mark_runnable(&mut self, coro: i64) {
        self.runnable.push_back(coro);
    }

    /// Make `handle` runnable again on the queue **of its own kind**: a task to
    /// the carrier's, a coroutine to the round's.
    ///
    /// Each queue's drain skips what it does not recognise, so a task woken into
    /// the coroutine queue would be parked forever — hence the routing here.
    ///
    /// The verdict says what **this** table could do; on a miss
    /// [`crate::thread::wake_task_homed`] posts the wake to the inbox the waiter
    /// named.
    pub(crate) fn wake_handle(&mut self, handle: i64) -> WakeOutcome {
        match self.map.get(&handle) {
            Some(TaskEntry::Stackful(_)) => {
                self.runnable_stackful.push_back(handle);
                WakeOutcome::Applied
            }
            // The block is on the carrier running the task: the wake must be
            // carried there.
            Some(TaskEntry::OnLoan) => WakeOutcome::HeldElsewhere,
            Some(TaskEntry::Thread(_))
            | Some(TaskEntry::Coro(_))
            | Some(TaskEntry::Done { .. })
            | Some(TaskEntry::Timer { .. })
            | Some(TaskEntry::Io(_))
            | Some(TaskEntry::Offload(_))
            | Some(TaskEntry::Handoff { .. }) => {
                self.runnable.push_back(handle);
                WakeOutcome::Applied
            }
            None => WakeOutcome::Absent,
        }
    }

    /// Return everything parked on `handle` to the queue of its own kind.
    ///
    /// The verdict is dropped: a recorded waiter parked **on this table**, so
    /// its block is here.
    fn wake_waiters(&mut self, handle: i64) {
        let Some(waiters) = self.waiters.remove(&handle) else {
            return;
        };
        for id in waiters {
            self.wake_handle(id);
        }
    }

    /// Drain the runnable coroutines under the caller's single borrow,
    /// marking each `running = true` in place and returning one
    /// [`RunnableCoro`] each. One pass: a stale id (already consumed, or a
    /// non-`Coro` / already-running entry the over-complete queue may carry)
    /// is skipped.
    pub(crate) fn take_runnable_tasks(&mut self) -> Vec<RunnableCoro> {
        // Two disjoint fields: the queue drains straight into the lookup, with
        // no intermediate list of ids.
        let Self { runnable, map, .. } = self;
        runnable
            .drain(..)
            .filter_map(|id| match map.get_mut(&id) {
                Some(TaskEntry::Coro(c)) if !c.running => {
                    c.running = true;
                    Some(RunnableCoro {
                        id,
                        resume: c.resume,
                        frame: c.frame,
                        frame_size: c.frame_size,
                        frame_drops: c.frame_drops,
                        frame_drop_count: c.frame_drop_count,
                        result_drop: c.result_drop,
                    })
                }
                _ => None,
            })
            .collect()
    }

    /// The nearest deadline anything of this table waits for — a live timer, or
    /// a parked task owed a wake — so the idle park ends no later than it.
    pub(crate) fn nearest_timer(&mut self) -> Option<Monotonic> {
        match (self.nearest_timer_row(), self.nearest_task_deadline()) {
            (Some(timer), Some(task)) => Some(timer.min(task)),
            (timer, task) => timer.or(task),
        }
    }

    /// The nearest live timer row's deadline, dropping any whose handle has
    /// already been consumed (the lingering-deadline case).
    fn nearest_timer_row(&mut self) -> Option<Monotonic> {
        loop {
            let &deadline = self.timers.keys().next()?;
            // Pop the bucket so the map can be read without aliasing the
            // `timers` borrow, prune consumed handles, reinsert if any live.
            let mut handles = self
                .timers
                .remove(&deadline)
                .expect("the key was just read from this map under &mut self");
            handles.retain(|h| matches!(self.map.get(h), Some(TaskEntry::Timer { .. })));
            if !handles.is_empty() {
                self.timers.insert(deadline, handles);
                return Some(deadline);
            }
        }
    }

    /// How many handles the timer index holds — what the growth test reads.
    #[cfg(test)]
    fn indexed_timers(&self) -> usize {
        self.timers.values().map(Vec::len).sum()
    }
}

#[cfg(test)]
mod tests {
    use crate::os_time::Monotonic;
    use crate::task_table::TaskTable;

    /// A timer consumed with no idle park in between leaves the index with its
    /// row: a loop of expired timers awaited one after another would otherwise
    /// grow the index by one entry per timer for the life of the thread.
    #[test]
    fn test_remove_takes_a_consumed_timer_out_of_its_index() {
        let mut table = TaskTable::default();
        let now = Monotonic::now();
        for handle in 1..=100 {
            table.insert_timer(handle, now);
            assert!(table.remove(&handle).is_some(), "the timer row is there");
        }
        assert_eq!(
            table.indexed_timers(),
            0,
            "every consumed timer left the index"
        );
    }

    /// A timer still pending keeps its entry when a sibling at the same deadline
    /// is consumed: the bucket is shared, and only the consumed handle leaves it.
    #[test]
    fn test_remove_keeps_a_live_timer_sharing_the_deadline() {
        let mut table = TaskTable::default();
        let later = Monotonic::now().saturating_add_millis(60_000);
        table.insert_timer(1, later);
        table.insert_timer(2, later);
        table.remove(&1);
        assert_eq!(table.indexed_timers(), 1);
        assert_eq!(table.nearest_timer(), Some(later));
    }
}

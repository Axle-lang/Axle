//! The mutating surface of [`TaskTable`]: every door that writes the map and
//! keeps its indices in step.
//!
//! A door here is either an insert that may make something runnable — which
//! queues it on the index of its own kind — or a removal that must wake
//! whatever parked on the row. The rule is the one the parent module states:
//! push on every transition that could make something live, never rely on
//! precise removal.

use super::{AbandonedOutcome, GivenUpThread, RunnableCoro, TaskEntry, TaskTable, UnstartedThread};
use crate::coro::types::{OwedWake, ResultDrop};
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

/// What a park arranged for its waiter.
enum DependencyWake {
    /// The dependency, its deadline or its watch will wake the waiter.
    Owed,
    /// The dependency has answered: the waiter is queued to look now.
    LookNow,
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
        match self.owe_wake_on(dep, handle) {
            DependencyWake::Owed => true,
            DependencyWake::LookNow => {
                self.runnable_stackful.push_back(handle);
                false
            }
        }
    }

    /// Arrange for `waiter` — a task or a coroutine parked on `dep` — to be
    /// woken once `dep` has an answer for it, the one classification both
    /// parks share.
    ///
    /// A dependency that settles through this table wakes its waiters when it
    /// does; a timer is also owed its deadline, since a timer cancelled before
    /// it fires is removed and the removal is the edge that wakes; an offload or
    /// an OS thread publishes from another thread, so its waiter is watched
    /// (`wake_when_settled`). None of them leaves the waiter queued, which would
    /// resume it every round to re-read an answer nothing has moved. A settled
    /// or absent dependency is an answer already: the waiter must look now.
    #[must_use]
    fn owe_wake_on(&mut self, dep: i64, waiter: i64) -> DependencyWake {
        match self.map.get(&dep) {
            Some(TaskEntry::Coro(_))
            | Some(TaskEntry::Io(_))
            | Some(TaskEntry::PrimitiveWait(_))
            | Some(TaskEntry::Stackful(_))
            | Some(TaskEntry::Handoff { .. })
            | Some(TaskEntry::OnLoan) => {
                self.waiters.entry(dep).or_default().push(waiter);
                DependencyWake::Owed
            }
            Some(TaskEntry::Timer { deadline }) => {
                let deadline = *deadline;
                self.waiters.entry(dep).or_default().push(waiter);
                self.wake_at(deadline, waiter);
                DependencyWake::Owed
            }
            Some(TaskEntry::Thread(_)) | Some(TaskEntry::Offload(_)) => {
                self.wake_when_settled(dep, waiter);
                DependencyWake::Owed
            }
            Some(TaskEntry::Done { .. }) | None => DependencyWake::LookNow,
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

    /// Forget the thread `handle` names, started or not. `None` when it names none: a
    /// joined thread left the table, and a task is not given up this way.
    pub(crate) fn give_up_thread(&mut self, handle: i64) -> Option<GivenUpThread> {
        if let Some(prepared) = self.take_unstarted_thread(handle) {
            return Some(GivenUpThread::Unstarted(prepared));
        }
        let names_a_thread = matches!(self.map.get(&handle), Some(TaskEntry::Thread(_)));
        match names_a_thread.then(|| self.remove(&handle)).flatten() {
            Some(TaskEntry::Thread(started)) => Some(GivenUpThread::Started(started)),
            _ => None,
        }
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

    /// Park coroutine `coro` on dependency `dep`, woken by what `dep` owes it
    /// ([`Self::owe_wake_on`]), or runnable at once when `dep` has already
    /// answered.
    pub(crate) fn park(&mut self, coro: i64, dep: i64) {
        match self.owe_wake_on(dep, coro) {
            DependencyWake::Owed => {}
            DependencyWake::LookNow => self.runnable.push_back(coro),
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
        match self.map.get_mut(&handle) {
            Some(TaskEntry::Stackful(_)) => {
                self.runnable_stackful.push_back(handle);
                WakeOutcome::Applied
            }
            // The block is on the carrier running the task: the wake must be
            // carried there.
            Some(TaskEntry::OnLoan) => WakeOutcome::HeldElsewhere,
            Some(TaskEntry::Coro(c)) if c.running => {
                c.owed_wake = OwedWake::WhileRunning;
                WakeOutcome::Applied
            }
            Some(TaskEntry::Thread(_))
            | Some(TaskEntry::Coro(_))
            | Some(TaskEntry::Done { .. })
            | Some(TaskEntry::Timer { .. })
            | Some(TaskEntry::Io(_))
            | Some(TaskEntry::PrimitiveWait(_))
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

    /// Take the one coroutine `id` for its first segment, marking it running.
    /// `None` for anything else — a row that is not a coroutine, or one already
    /// running.
    ///
    /// The id `axle_coro_create` queued leaves the runnable queue with it: left
    /// there, the next round would resume a machine its first segment parked,
    /// once, to re-read an answer nothing has moved.
    pub(crate) fn take_runnable_coro(&mut self, id: i64) -> Option<RunnableCoro> {
        match self.map.get_mut(&id) {
            Some(TaskEntry::Coro(c)) if !c.running => {
                let coro = RunnableCoro::taking(id, c);
                self.unqueue(id);
                Some(coro)
            }
            Some(
                TaskEntry::Coro(_)
                | TaskEntry::Thread(_)
                | TaskEntry::Done { .. }
                | TaskEntry::Timer { .. }
                | TaskEntry::Io(_)
                | TaskEntry::PrimitiveWait(_)
                | TaskEntry::Offload(_)
                | TaskEntry::Handoff { .. }
                | TaskEntry::Stackful(_)
                | TaskEntry::OnLoan,
            )
            | None => None,
        }
    }

    /// Drop `id` from the runnable queue: from its back, where the create that
    /// queued it put it, or from wherever a create nested in between left it.
    fn unqueue(&mut self, id: i64) {
        match self.runnable.back() {
            Some(&last) if last == id => {
                self.runnable.pop_back();
            }
            Some(_) | None => self.runnable.retain(|&queued| queued != id),
        }
    }

    /// Drain the runnable coroutines under the caller's single borrow into
    /// `batch`, marking each `running = true` in place. `batch` is emptied
    /// first: it is this pass's batch, not a tail to append to. One pass: a
    /// stale id (already consumed, or a non-`Coro` / already-running entry the
    /// over-complete queue may carry) is skipped.
    pub(crate) fn take_runnable_tasks(&mut self, batch: &mut Vec<RunnableCoro>) {
        batch.clear();
        // Two disjoint fields: the queue drains straight into the caller's
        // batch, with no intermediate list of ids.
        let Self { runnable, map, .. } = self;
        batch.extend(runnable.drain(..).filter_map(|id| match map.get_mut(&id) {
            Some(TaskEntry::Coro(c)) if !c.running => Some(RunnableCoro::taking(id, c)),
            Some(
                TaskEntry::Coro(_)
                | TaskEntry::Thread(_)
                | TaskEntry::Done { .. }
                | TaskEntry::Timer { .. }
                | TaskEntry::Io(_)
                | TaskEntry::PrimitiveWait(_)
                | TaskEntry::Offload(_)
                | TaskEntry::Handoff { .. }
                | TaskEntry::Stackful(_)
                | TaskEntry::OnLoan,
            )
            | None => None,
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use crate::coro::types::{CoroFrame, CoroOrigin, HandedArguments, ResultDrop};
    use crate::coro::CoroTask;
    use crate::handle_bind::RunOrigin;
    use crate::os_time::Monotonic;
    use crate::task_table::{RunnableCoro, TaskEntry, TaskTable};

    /// A resume function the tests never call: they drain frames, not run them.
    extern "C" fn never_resumed(_frame: *mut u8) -> i64 {
        0
    }

    /// The frame of a coroutine nothing resumes or tears down.
    const NO_FRAME: CoroFrame = CoroFrame {
        resume: never_resumed,
        base: ptr::null_mut(),
        size: 0,
        drops: ptr::null(),
        drop_count: 0,
        handed: HandedArguments::NONE,
    };

    /// The batch the table drains into belongs to the pass, not to a tail: it
    /// is emptied first, so a caller reusing one `Vec` never sees a previous
    /// pass's coroutines. A stale queued id is skipped, and a drained
    /// coroutine is marked running so the next pass does not resume it again.
    #[test]
    fn test_take_runnable_tasks_empties_the_batch_and_skips_stale_ids() {
        const LIVE: i64 = 0xD_0001;
        const SETTLED: i64 = 0xD_0002;
        const UNKNOWN: i64 = 0xD_0003;

        let mut table = TaskTable::default();
        table.insert_coro(
            LIVE,
            CoroTask::unstarted(
                NO_FRAME,
                CoroOrigin::Spawned(RunOrigin::Owned),
                ResultDrop::None,
            ),
        );
        // A settled row queued anyway, and a handle this table never held: the
        // over-complete queue offers both, and the drain must skip them.
        table.insert_plain(
            SETTLED,
            TaskEntry::Done {
                result: 0,
                exception: None,
                result_drop: ResultDrop::None,
            },
        );
        table.mark_runnable(SETTLED);
        table.mark_runnable(UNKNOWN);

        let mut batch = vec![RunnableCoro {
            id: 0xDEAD,
            frame: NO_FRAME,
            result_drop: ResultDrop::None,
        }];
        table.take_runnable_tasks(&mut batch);

        assert_eq!(
            batch.len(),
            1,
            "a previous pass's batch survived the drain, or a stale id did not"
        );
        assert_eq!(batch[0].id, LIVE);
        assert!(
            matches!(table.get(&LIVE), Some(TaskEntry::Coro(c)) if c.running),
            "a drained coroutine was not marked running, so the next pass resumes it twice"
        );

        table.take_runnable_tasks(&mut batch);
        assert!(
            batch.is_empty(),
            "a pass with nothing runnable left the previous batch in place"
        );
    }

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

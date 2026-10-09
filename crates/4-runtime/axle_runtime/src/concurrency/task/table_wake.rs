//! The wakes a parked stackful task is owed by something that never writes a
//! row of this table: a deadline of its own, a timer, an offload or an OS thread
//! finishing.
//!
//! A dependency that settles through [`TaskTable::insert_done`] wakes its
//! waiters from there. These do not: a timer is ready the moment the clock
//! passes it, and an offload or a thread publishes its outcome from another
//! thread. A task parked on one is therefore filed back with no queue entry and
//! registered here, and [`TaskTable::wake_due`] — run once per round of the
//! loop — makes it runnable when the answer has changed. Re-queuing it instead
//! would switch into it on every step to re-read an answer nothing had moved,
//! and a step that ran a task is a step that reports progress, so the carrier
//! would never park.
//!
//! Entry: a task about to park registers itself, before the switch that files
//! its block back — nothing of this thread runs between the two, so no wake can
//! find the block missing. Exit: each registration is spent by one wake, or
//! pruned once its task has left the table.

use crate::os_time::Monotonic;

use super::{SettleWatch, TaskEntry, TaskMap, TaskTable};

impl TaskTable {
    /// Owe `task` a wake once `deadline` has passed.
    pub(crate) fn wake_at(&mut self, deadline: Monotonic, task: i64) {
        self.task_deadlines.entry(deadline).or_default().push(task);
    }

    /// Owe `task` a wake once `dep` — an offload or an OS thread — has finished.
    pub(crate) fn wake_when_settled(&mut self, dep: i64, task: i64) {
        self.settle_watch.push(SettleWatch { dep, task });
    }

    /// Whether any parked task is owed a wake by a deadline or a watched
    /// dependency — the question a round asks before it reads the clock for
    /// [`Self::wake_due`], which on most rounds would find nothing.
    pub(crate) fn owes_wakes(&self) -> bool {
        !self.task_deadlines.is_empty() || !self.settle_watch.is_empty()
    }

    /// Make runnable every task whose deadline has passed or whose watched
    /// dependency has finished. `true` when any was woken.
    pub(crate) fn wake_due(&mut self, now: Monotonic) -> bool {
        let mut due: Vec<i64> = Vec::new();
        while let Some(entry) = self.task_deadlines.first_entry() {
            if *entry.key() > now {
                break;
            }
            due.extend(entry.remove());
        }
        let map = &self.map;
        self.settle_watch.retain(|watch| {
            let waiting = still_pending(map, watch.dep, now);
            if !waiting {
                due.push(watch.task);
            }
            waiting
        });
        let woke = !due.is_empty();
        // The verdict is dropped for the reason `wake_waiters` drops it: a task
        // registered here parked in this table, so its block is here.
        for task in due {
            self.wake_handle(task);
        }
        woke
    }

    /// The nearest deadline a parked task is owed a wake at, dropping the ones
    /// whose task has left the table.
    pub(crate) fn nearest_task_deadline(&mut self) -> Option<Monotonic> {
        loop {
            let mut entry = self.task_deadlines.first_entry()?;
            let deadline = *entry.key();
            let map = &self.map;
            entry
                .get_mut()
                .retain(|task| matches!(map.get(task), Some(TaskEntry::Stackful(_))));
            if !entry.get().is_empty() {
                return Some(deadline);
            }
            entry.remove();
        }
    }
}

/// Whether `dep` is still an answer a parked task must wait for.
///
/// Only an unfinished offload, an unfinished thread and an unexpired timer
/// are. Every other answer — settled, consumed, absent — is one the task has
/// to look at, so it is woken: a wake is a permission to look, and the look
/// is what raises a miss.
///
/// Over the rows alone rather than the table, so [`TaskTable::wake_due`] can
/// ask it while it prunes the watch list in place.
fn still_pending(map: &TaskMap, dep: i64, now: Monotonic) -> bool {
    match map.get(&dep) {
        Some(TaskEntry::Offload(slot)) => !slot.is_finished(),
        Some(TaskEntry::Thread(thread)) => !thread.is_finished(),
        Some(TaskEntry::Timer { deadline }) => now < *deadline,
        Some(TaskEntry::Coro(_))
        | Some(TaskEntry::Done { .. })
        | Some(TaskEntry::Io(_))
        | Some(TaskEntry::Handoff { .. })
        | Some(TaskEntry::Stackful(_))
        | Some(TaskEntry::OnLoan)
        | None => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::os_time::Monotonic;
    use crate::task_table::TaskTable;

    /// A deadline that has passed is spent by the wake it owes, once.
    #[test]
    fn test_wake_due_spends_a_passed_deadline_once() {
        let mut table = TaskTable::default();
        let now = Monotonic::now();
        table.wake_at(now, 7);
        assert!(table.wake_due(now), "a passed deadline wakes its task");
        assert!(!table.wake_due(now), "a spent deadline wakes nothing again");
    }

    /// A deadline still ahead wakes nothing, and stays owed.
    #[test]
    fn test_wake_due_leaves_a_future_deadline_owed() {
        let mut table = TaskTable::default();
        let now = Monotonic::now();
        let later = now.saturating_add_millis(60_000);
        table.wake_at(later, 7);
        assert!(!table.wake_due(now));
        assert!(table.wake_due(later));
    }

    /// A watched dependency the table no longer holds is an answer to look at:
    /// its task is woken rather than left waiting on a row nothing will settle.
    #[test]
    fn test_wake_due_wakes_a_task_watching_an_absent_dependency() {
        let mut table = TaskTable::default();
        table.wake_when_settled(i64::MAX - 11, 7);
        assert!(table.wake_due(Monotonic::now()));
        assert!(!table.wake_due(Monotonic::now()), "the watch is spent");
    }

    /// The round reads the clock only when this says a wake is owed, so it must
    /// say so for each kind of registration and stop once they are spent.
    #[test]
    fn test_owes_wakes_follows_the_registrations() {
        let mut table = TaskTable::default();
        assert!(!table.owes_wakes(), "an empty table owes nothing");
        table.wake_at(Monotonic::now(), 7);
        assert!(table.owes_wakes(), "a deadline is owed");
        assert!(table.wake_due(Monotonic::now()));
        assert!(!table.owes_wakes(), "a spent deadline is owed no more");
        table.wake_when_settled(i64::MAX - 12, 8);
        assert!(table.owes_wakes(), "a watched dependency is owed");
        assert!(table.wake_due(Monotonic::now()));
        assert!(!table.owes_wakes(), "a spent watch is owed no more");
    }

    /// A deadline whose task has left the table is not the nearest one: the
    /// idle park would otherwise wake for a task that is not there.
    #[test]
    fn test_nearest_task_deadline_drops_a_task_that_left() {
        let mut table = TaskTable::default();
        table.wake_at(Monotonic::now(), 7);
        assert!(table.nearest_task_deadline().is_none());
    }
}

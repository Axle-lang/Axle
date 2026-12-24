//! The waiters parked on one primitive, in the order they arrived.

use alloc::sync::Arc;
use std::collections::{HashMap, VecDeque};

use crate::hash::FxBuildHasher;
use crate::inbox::CarrierInbox;
use crate::thread::wake_task_homed;

/// One waiter on a primitive: a parked task or coroutine, or a plain frame
/// parked on its thread's inbox.
///
/// Woken differently: a task or a coroutine is made runnable on the thread
/// holding its row; a frame has no row, so its wake nudges its thread's inbox.
#[derive(Clone)]
pub(crate) enum Waiter {
    /// A task or a coroutine, by its handle, and the inbox of the thread whose
    /// table holds its row.
    ///
    /// Neither moves once it has run — a task's block, a coroutine's frame —
    /// so the thread that registers the wait is the one that must resume it,
    /// and the table there routes the wake to the queue of the row's kind.
    /// Naming that thread's inbox here is what lets any releaser reach it: the
    /// handle alone says which carrier owns the row, and a thread outside the
    /// pool is owner of nothing a peer could look up.
    Handle {
        handle: i64,
        home: Arc<CarrierInbox>,
    },
    /// A plain frame, by the inbox its thread parks on while it waits.
    Frame(Arc<CarrierInbox>),
}

/// Who a [`Waiter`] is, as a key: two waiters are the same one exactly when
/// their keys are equal — the same handle, or the same thread's inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum WaiterKey {
    Handle(i64),
    /// The inbox's address. Stable while the key is live, because the queue
    /// entry it was registered with holds a reference to that inbox.
    Frame(usize),
}

impl Waiter {
    fn key(&self) -> WaiterKey {
        match self {
            Waiter::Handle { handle, .. } => WaiterKey::Handle(*handle),
            Waiter::Frame(inbox) => WaiterKey::Frame(Arc::as_ptr(inbox) as usize),
        }
    }

    /// Make this waiter look again. Called with the primitive's lock released:
    /// a task's wake touches the carrier's table, and the woken waiter takes
    /// the primitive's lock again on its way back in.
    fn wake(self) {
        match self {
            Waiter::Handle { handle, home } => wake_task_homed(handle, &home),
            Waiter::Frame(inbox) => inbox.nudge(),
        }
    }
}

/// How many superseded entries the queue may carry beyond the live ones before
/// a removal compacts it.
const COMPACT_SLACK: usize = 16;

/// One registration in the queue: the waiter, and the ticket that says whether
/// it is still the live registration of that waiter.
struct Entry {
    ticket: u64,
    waiter: Waiter,
}

/// The waiters parked on one primitive.
///
/// First in, first out — so a single wake reaches the longest waiter — and
/// each waiter at most once, so a re-parked waiter never spends a release's one
/// wake on itself.
///
/// Amortised constant time: `live` maps each waiter to the ticket of its one
/// live entry, leaving only drops it from `live`, and superseded queue entries
/// are skipped on take and swept once they outnumber the live ones.
#[derive(Default)]
pub struct WaitList {
    queue: VecDeque<Entry>,
    live: HashMap<WaiterKey, u64, FxBuildHasher>,
    next_ticket: u64,
}

impl WaitList {
    /// An empty list, constructible in a `const` so a primitive holding one can
    /// be a `static`.
    pub const fn new() -> WaitList {
        WaitList {
            queue: VecDeque::new(),
            live: HashMap::with_hasher(FxBuildHasher::new()),
            next_ticket: 0,
        }
    }

    /// Register `waiter`, once.
    pub(crate) fn push(&mut self, waiter: &Waiter) {
        let key = waiter.key();
        if self.live.contains_key(&key) {
            return;
        }
        let ticket = self.next_ticket;
        self.next_ticket = ticket.wrapping_add(1);
        self.live.insert(key, ticket);
        self.queue.push_back(Entry {
            ticket,
            waiter: waiter.clone(),
        });
    }

    /// Take `waiter` off the list — what a waiter does once its wait is over.
    pub(crate) fn remove(&mut self, waiter: &Waiter) {
        if self.live.remove(&waiter.key()).is_some() {
            self.compact_if_sparse();
        }
    }

    /// The longest waiter, taken off the list.
    pub(crate) fn pop(&mut self) -> Option<Waiter> {
        while let Some(entry) = self.queue.pop_front() {
            let key = entry.waiter.key();
            if self.live.get(&key) == Some(&entry.ticket) {
                self.live.remove(&key);
                return Some(entry.waiter);
            }
        }
        None
    }

    /// Every waiter, taken off the list in arrival order.
    pub(crate) fn drain(&mut self) -> VecDeque<Waiter> {
        let queue = core::mem::take(&mut self.queue);
        let live = core::mem::take(&mut self.live);
        queue
            .into_iter()
            .filter(|entry| live.get(&entry.waiter.key()) == Some(&entry.ticket))
            .map(|entry| entry.waiter)
            .collect()
    }

    /// Sweep the superseded entries out of the queue once they outnumber the
    /// live ones, keeping the order of the rest.
    fn compact_if_sparse(&mut self) {
        let superseded = self.queue.len().saturating_sub(self.live.len());
        if superseded <= self.live.len().saturating_add(COMPACT_SLACK) {
            return;
        }
        let live = &self.live;
        self.queue
            .retain(|entry| live.get(&entry.waiter.key()) == Some(&entry.ticket));
    }

    /// How many waiters are parked. Test-only: the runtime acts on the list by
    /// taking from it, and never has a reason to ask it for a count.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.live.len()
    }

    /// Whether no waiter is parked, on the same terms as [`WaitList::len`].
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    /// How many entries the queue holds, superseded ones included — what the
    /// compaction bounds.
    #[cfg(test)]
    fn entries_held(&self) -> usize {
        self.queue.len()
    }
}

/// Wake `waiter` if there is one, with the primitive's lock released.
pub(crate) fn wake(waiter: Option<Waiter>) {
    if let Some(waiter) = waiter {
        waiter.wake();
    }
}

/// Wake every waiter in `waiters`, under the same condition as [`wake`].
pub(crate) fn wake_all(waiters: VecDeque<Waiter>) {
    waiters.into_iter().for_each(Waiter::wake);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(handle: i64) -> Waiter {
        Waiter::Handle {
            handle,
            home: Arc::new(CarrierInbox::new()),
        }
    }

    fn handles(list: &mut WaitList) -> Vec<i64> {
        list.drain()
            .into_iter()
            .map(|w| match w {
                Waiter::Handle { handle, .. } => handle,
                Waiter::Frame(_) => -1,
            })
            .collect()
    }

    /// A task that parks again after a wake that found the primitive taken is
    /// still one waiter, not two.
    #[test]
    fn test_push_registers_a_handle_once() {
        let mut list = WaitList::new();
        list.push(&task(7));
        list.push(&task(7));
        assert_eq!(list.len(), 1);
    }

    /// A frame is one waiter per thread, whatever it re-registers with.
    #[test]
    fn test_push_registers_a_frame_once() {
        let inbox = Arc::new(CarrierInbox::new());
        let mut list = WaitList::new();
        list.push(&Waiter::Frame(Arc::clone(&inbox)));
        list.push(&Waiter::Frame(Arc::clone(&inbox)));
        list.push(&Waiter::Frame(Arc::new(CarrierInbox::new())));
        assert_eq!(list.len(), 2);
        list.remove(&Waiter::Frame(inbox));
        assert_eq!(list.len(), 1);
    }

    /// The longest waiter is the one a single wake reaches.
    #[test]
    fn test_pop_answers_in_arrival_order() {
        let mut list = WaitList::new();
        for handle in [3, 1, 2] {
            list.push(&task(handle));
        }
        assert_eq!(handles(&mut list), vec![3, 1, 2]);
        assert!(list.pop().is_none());
    }

    /// A waiter that is done leaves, and the order of the others survives it.
    #[test]
    fn test_remove_takes_one_handle_and_keeps_the_order() {
        let mut list = WaitList::new();
        for handle in [1, 2, 3] {
            list.push(&task(handle));
        }
        list.remove(&task(2));
        list.remove(&task(9));
        assert_eq!(handles(&mut list), vec![1, 3]);
        assert!(list.is_empty());
    }

    /// A waiter that leaves and registers again queues behind the ones that
    /// stayed, and its superseded entry is never handed out.
    #[test]
    fn test_a_waiter_that_registers_again_queues_at_the_back_once() {
        let mut list = WaitList::new();
        for handle in [1, 2, 3] {
            list.push(&task(handle));
        }
        list.remove(&task(1));
        list.push(&task(1));
        assert_eq!(handles(&mut list), vec![2, 3, 1]);
    }

    /// Waiters that come and go without a release never piling up: the queue
    /// stays within a constant of the live count, whatever the churn.
    #[test]
    fn test_churn_without_a_release_keeps_the_queue_bounded() {
        let mut list = WaitList::new();
        list.push(&task(0));
        for handle in 1..10_000 {
            list.push(&task(handle));
            list.remove(&task(handle));
        }
        assert_eq!(list.len(), 1);
        assert!(
            list.entries_held() <= 2 + 2 * COMPACT_SLACK,
            "{} entries held for one live waiter",
            list.entries_held()
        );
        assert_eq!(handles(&mut list), vec![0]);
    }

    /// Registering and leaving cost a constant each, not a scan: a scan per
    /// operation would make this quadratic, far past the bound.
    #[test]
    fn test_many_waiters_register_and_leave_in_linear_time() {
        const WAITERS: i64 = 100_000;
        let started = std::time::Instant::now();
        let mut list = WaitList::new();
        for handle in 0..WAITERS {
            list.push(&task(handle));
        }
        for handle in 0..WAITERS {
            list.remove(&task(handle));
        }
        assert!(list.is_empty());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "filling and emptying {WAITERS} waiters took {:?}",
            started.elapsed()
        );
    }
}

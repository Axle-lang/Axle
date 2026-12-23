//! The per-carrier inbox: where a completion owed to this carrier is delivered.
//!
//! This file holds the queues and the producers' and the carrier's doors on
//! them; [`super::slot`] holds the thread's one inbox and [`super::notifier_wait`]
//! the park that waits on it.
//!
//! A task that hands a blocking call to the pool parks, and its carrier is told
//! the work is done here, on an inbox of its own: the pool's process-wide
//! completion condvar wakes whoever is parked for **any** job, and a carrier can
//! only settle a handle filed in its own task table.
//!
//! Entry: [`current_inbox`] mints this thread's inbox on the first handoff it
//! submits, the first wait a plain frame makes or the first OS thread it files,
//! and hands back a clone for whatever must reach the thread later — the job, the
//! frame's waiter or the thread's end. Exit: everything pushed
//! on the inbox — a kicked handoff handle, a loaned task's result, a wake a peer
//! carried here — is taken by the carrier's own drain. [`install`] is the one
//! replacement, and it runs at carrier boot before anything can submit: a
//! carrier spawned by the registry adopts the inbox the registry built for it,
//! so the worker's kick and the carrier's drain always address the same one.
//!
//! Only this thread can act on the three queues: a handoff's row and a lent
//! task's row are in this carrier's table, and a carried wake names a task whose
//! block is in it. Beside them sits one flag, [`CarrierInbox::nudge`]'s, for a
//! wake that carries nothing: a publish that picked this carrier, a release a
//! frame of this thread waits on, the end of an OS thread it filed.
//!
//! A **plain frame** (`main`, a `Thread::run` body) also parks here while it
//! waits for a primitive, registering the inbox as its waiter for the release to
//! [`nudge`](CarrierInbox::nudge). A thread that is no carrier builds one on its
//! first such wait.
//!
//! # Publish, then kick
//!
//! A worker publishes the outcome into its slot and only then pushes the handle
//! here and notifies, so a woken carrier can read the outcome it was woken for.
//! The push and the notify share this inbox's lock, so a wake cannot slip
//! between a carrier finding the queue empty and committing to the park.
//!
//! # A wake is never lost
//!
//! A kick that arrives while the carrier is busy stays queued for the next
//! drain; one that arrives as it goes to park is seen by the park's emptiness
//! test, which runs under the producers' lock. The drain is idempotent: a handle
//! with no `Handoff` row is dropped at the lookup. The [`MAX_PARK`](crate::coro_scheduler::idle_park::MAX_PARK)
//! ceiling bounds the waits whose wake has no such lock, not these.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::io_poller::ReactorNotifier;
use crate::sync::{Condvar, Mutex};

use super::messages::Loan;

/// Everything pushed on an inbox, under one lock.
///
/// One mutex for every queue: a park tests the whole inbox for emptiness, and a
/// queue behind its own lock could take a push between that test and the park
/// — the lost wakeup [`CarrierInbox::wait`] exists to prevent.
pub(super) struct Queues {
    /// Handles whose outcome is published and waiting to be filed. Kicked
    /// exactly once per handoff, which keeps `outstanding` exact: the drain
    /// counts one settle per entry.
    pub(super) kicked: Vec<i64>,
    /// Results of tasks a peer ran on this carrier's behalf, in the order they
    /// were posted. Taken whole by [`CarrierInbox::take_loans`].
    pub(super) loans: VecDeque<Loan>,
    /// Handles a peer was told to wake whose block is in this carrier's table.
    /// Taken whole by [`CarrierInbox::take_woken`]; a duplicate costs one lookup
    /// that finds the row already runnable.
    pub(super) woken: Vec<i64>,
    /// A primitive a plain frame waits on was released, or a filed OS thread
    /// ended. A flag, not a queue: the thread re-tests everything on waking.
    pub(super) look_again: bool,
    /// The way to end this thread's wait on its event queue, present only while
    /// [`CarrierInbox::park_in_reactor`] is inside that wait. A producer that
    /// finds it notifies it, since the condvar cannot reach a thread blocked in
    /// the kernel.
    pub(super) reactor: Option<ReactorNotifier>,
}

impl Queues {
    /// Whether anything is waiting for the carrier, a nudge included.
    pub(super) fn has_arrived(&self) -> bool {
        self.look_again
            || !self.kicked.is_empty()
            || !self.loans.is_empty()
            || !self.woken.is_empty()
    }

    /// End the park this inbox's thread is in, whichever it is in: `parked` is
    /// the condvar it may be waiting on and [`Self::reactor`] the event queue.
    /// Called by every producer with the lock held.
    pub(super) fn signal(&self, parked: &Condvar) {
        parked.notify_one();
        if let Some(reactor) = &self.reactor {
            reactor.notify();
        }
    }
}

/// What has been pushed on one carrier's inbox, and the park that waits on it.
pub(crate) struct CarrierInbox {
    /// The three queues and the nudge flag.
    pub(super) queues: Mutex<Queues>,
    /// Notified by every producer with the queues' lock held.
    pub(super) arrived: Condvar,
    /// A queue was pushed on since the carrier last asked
    /// ([`Self::take_posted`]), so an idle step can skip the lock. Raised under
    /// the lock before the notify and cleared **before** the drain, so no push
    /// is missed; a stale read costs a step, never a park, which tests the
    /// queues themselves.
    posted: AtomicBool,
    /// Handoffs submitted and not yet settled. Written and read by the carrier
    /// alone; the queue's lock orders a kick against a drain, so `Relaxed`.
    outstanding: AtomicUsize,
    /// Tasks lent to a peer whose result is not yet taken back. Written only on
    /// this carrier, so lock-free like `outstanding`.
    lent: AtomicUsize,
    /// The count of [`Queues::woken`]. Two writers — a peer posting, this
    /// carrier taking — so a hint: a lagged read only picks the park ceiling.
    wake_pending: AtomicUsize,
    /// Waits of this thread registered on a primitive right now, a plain
    /// frame's or a parked task's; this thread alone writes and reads it.
    waiting: AtomicUsize,
    /// OS threads this thread filed whose body has not ended; ordered by the
    /// body's finish lock and read as a hint like [`Self::wake_pending`].
    threads_running: AtomicUsize,
}

impl CarrierInbox {
    pub(crate) fn new() -> Self {
        Self {
            queues: Mutex::new(Queues {
                kicked: Vec::new(),
                loans: VecDeque::new(),
                woken: Vec::new(),
                look_again: false,
                reactor: None,
            }),
            arrived: Condvar::new(),
            posted: AtomicBool::new(false),
            outstanding: AtomicUsize::new(0),
            lent: AtomicUsize::new(0),
            wake_pending: AtomicUsize::new(0),
            waiting: AtomicUsize::new(0),
            threads_running: AtomicUsize::new(0),
        }
    }

    /// Note a handoff submitted on this carrier. Called **before** the job
    /// reaches the pool: a kick landing first would leave the counter non-zero
    /// for good, and every later park on the long ceiling.
    pub(crate) fn note_submitted(&self) {
        self.outstanding.fetch_add(1, Ordering::Relaxed);
    }

    /// Note a handoff settled. Paired one-for-one with [`Self::note_submitted`]
    /// by the drain, which settles exactly the handles it took off the queue.
    pub(crate) fn note_settled(&self) {
        self.outstanding.fetch_sub(1, Ordering::Relaxed);
    }

    /// Note a task of this carrier's handed to a peer. Called **before** the
    /// publish, for the reason [`Self::note_submitted`] is.
    pub(crate) fn note_lent(&self) {
        self.lent.fetch_add(1, Ordering::Relaxed);
    }

    /// Note a loaned result taken back. Paired one-for-one with
    /// [`Self::note_lent`] by [`Self::take_loans`].
    pub(crate) fn note_returned(&self) {
        self.lent.fetch_sub(1, Ordering::Relaxed);
    }

    /// Whether anything is on its way to this inbox: a handoff submitted, a
    /// task lent out, a wake carried here by a peer, a wait registered on a
    /// primitive, or an OS thread this thread filed still running.
    ///
    /// Each is something only **this** thread can act on, arriving here, so any
    /// of them parks the thread on its inbox rather than the poll tick.
    ///
    /// `Relaxed` and outside the queue lock because it only chooses how long a
    /// park may last; the park's own emptiness test under the lock is what
    /// keeps a wake from being lost.
    pub(crate) fn has_outstanding(&self) -> bool {
        self.outstanding.load(Ordering::Relaxed) > 0
            || self.lent.load(Ordering::Relaxed) > 0
            || self.wake_pending.load(Ordering::Relaxed) > 0
            || self.waiting.load(Ordering::Relaxed) > 0
            || self.threads_running.load(Ordering::Relaxed) > 0
    }

    /// Note an OS thread this thread filed that is still running. Called under
    /// the thread's own finish lock, and only while it has not ended, so the
    /// matching [`Self::thread_ended`] is always the later of the two.
    pub(crate) fn note_thread_running(&self) {
        self.threads_running.fetch_add(1, Ordering::Relaxed);
    }

    /// An OS thread [`Self::note_thread_running`] counted has ended: uncount it
    /// and wake the thread that filed it to look at its table again.
    pub(crate) fn thread_ended(&self) {
        let mut queues = self.queues.lock();
        self.threads_running.fetch_sub(1, Ordering::Relaxed);
        queues.look_again = true;
        queues.signal(&self.arrived);
    }

    /// Note a wait of this thread registered on a primitive — a plain frame's,
    /// or a task's parked on it — for as long as the returned guard lives. The
    /// release that satisfies it nudges this inbox or posts a wake to it, so the
    /// park waits here, not on the poll tick.
    pub(crate) fn waiting(self: &Arc<Self>) -> Waiting {
        self.waiting.fetch_add(1, Ordering::Relaxed);
        Waiting {
            inbox: Arc::clone(self),
        }
    }

    /// Wake the plain frame parked on this inbox: a primitive it registered on
    /// was released. The flag and the notify are one critical section, so a
    /// frame that looked at a quiet inbox and then parked cannot miss this.
    pub(crate) fn nudge(&self) {
        let mut queues = self.queues.lock();
        queues.look_again = true;
        queues.signal(&self.arrived);
    }

    /// Announce that `handle`'s outcome is published. The worker's half, and
    /// the only writer: the push and the notify are one critical section, so a
    /// carrier that looked at an empty queue and then parked cannot miss this.
    pub(crate) fn kick(&self, handle: i64) {
        let mut queues = self.queues.lock();
        queues.kicked.push(handle);
        self.posted.store(true, Ordering::Release);
        queues.signal(&self.arrived);
    }

    /// Deliver the result of a task a peer ran for this carrier.
    ///
    /// Same contract as [`Self::kick`], on the other queue: the push and the
    /// notify are one critical section.
    pub(crate) fn post_loan(&self, loan: Loan) {
        let mut queues = self.queues.lock();
        queues.loans.push_back(loan);
        self.posted.store(true, Ordering::Release);
        queues.signal(&self.arrived);
    }

    /// Carry a wake for `handle` to the carrier holding its block.
    ///
    /// Same contract as [`Self::kick`], on the third queue: the push, the count
    /// and the notify are one critical section, so a carrier that looked at an
    /// empty inbox and then parked cannot miss this.
    pub(crate) fn post_wake(&self, handle: i64) {
        let mut queues = self.queues.lock();
        queues.woken.push(handle);
        self.wake_pending.fetch_add(1, Ordering::Relaxed);
        self.posted.store(true, Ordering::Release);
        queues.signal(&self.arrived);
    }

    /// Whether anything was pushed on a queue since the last call, clearing the
    /// answer — see the `posted` field. A caller told `true` drains every queue.
    /// A load decides before the swap takes the line: almost every step is a "no".
    pub(crate) fn take_posted(&self) -> bool {
        self.posted.load(Ordering::Relaxed) && self.posted.swap(false, Ordering::Acquire)
    }

    /// Take every handle kicked since the last drain.
    pub(crate) fn drain(&self) -> Vec<i64> {
        core::mem::take(&mut self.queues.lock().kicked)
    }

    /// Take every result posted since the last settle round.
    pub(crate) fn take_loans(&self) -> VecDeque<Loan> {
        core::mem::take(&mut self.queues.lock().loans)
    }

    /// Whether a peer has posted `handle`'s result and no settle round has
    /// filed it yet — the answer a liveness peek needs for a lent task's marker
    /// row, since a peek runs no step and so files nothing.
    ///
    /// The drain and the peek run on this inbox's own thread, so a result is
    /// either still queued here or already filed as the row's `Done`.
    pub(crate) fn holds_completion(&self, handle: i64) -> bool {
        self.queues
            .lock()
            .loans
            .iter()
            .any(|loan| loan.handle() == handle)
    }

    /// Take every wake carried here since the last round.
    ///
    /// The count is decremented by what was taken, under the same lock the
    /// producer took, so it cannot drift from the queue it mirrors.
    pub(crate) fn take_woken(&self) -> Vec<i64> {
        let mut queues = self.queues.lock();
        let woken = core::mem::take(&mut queues.woken);
        self.wake_pending.fetch_sub(woken.len(), Ordering::Relaxed);
        woken
    }
}

/// A wait registered on a primitive, counted on its thread's inbox for the
/// guard's lifetime — see [`CarrierInbox::waiting`].
///
/// Owns a share of the inbox, so a wait that outlives a stack frame — a
/// coroutine parked on a primitive across resumes — keeps its count in its row.
pub(crate) struct Waiting {
    inbox: Arc<CarrierInbox>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.inbox.waiting.fetch_sub(1, Ordering::Relaxed);
    }
}

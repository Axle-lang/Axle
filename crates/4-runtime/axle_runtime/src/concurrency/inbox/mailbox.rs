//! The per-carrier inbox: where a completion owed to this carrier is delivered.
//!
//! A task that hands a blocking call to the pool parks, and the carrier that
//! owns it has to be told when the work is done. It is told here, on an inbox
//! of its own, rather than on the pool's process-wide completion condvar: that
//! one wakes whoever is parked on it for **any** job in the process, and a
//! carrier can only ever settle a handle filed in its own task table.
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
//! What the three queues have in common is that this thread is the only one that
//! can act on them: a handoff's row and a lent task's row are in this carrier's
//! table, and a carried wake names a task whose block is in it. Beside them sits
//! one flag, [`CarrierInbox::nudge`]'s, for a wake that carries nothing: a
//! publish that picked this carrier, a release a frame of this thread waits on,
//! the end of an OS thread it filed.
//!
//! The inbox is also what a **plain frame** of this thread — `main`, a
//! `Thread::run` body — parks on while it waits for a primitive: the frame
//! registers the inbox as its waiter, and the release that can satisfy it
//! [`nudges`](CarrierInbox::nudge) the inbox. A thread that is no carrier builds
//! one on its first such wait.
//!
//! # Publish, then kick
//!
//! A worker publishes the job's outcome into its slot and only then pushes the
//! handle here and notifies — the order the pool's broadcast keeps too, and
//! what lets a woken carrier read the outcome it was woken for. The push and
//! the notify both happen under this inbox's own lock, so a wake cannot slip
//! between a carrier finding the queue empty and its committing to the park.
//!
//! # A wake is never lost
//!
//! A kick that arrives while the carrier is busy stays queued and the next
//! round's drain takes it; one that arrives as the carrier goes to park is seen
//! by the park's own emptiness test, which runs under the producers' lock. The
//! drain is idempotent: a handle it finds no `Handoff` row for is dropped on the
//! floor of the lookup. The [`MAX_PARK`](crate::coro_scheduler::idle_park::MAX_PARK)
//! ceiling bounds the waits whose wake has no such lock, not these.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use core::time::Duration;
use std::collections::VecDeque;
use std::sync::Arc;

use crate::io_poller::ReactorNotifier;
use crate::lazy_slot::LazySlot;
use crate::sync::{Condvar, Mutex};

use super::messages::Loan;

thread_local! {
    /// This thread's inbox, built on first use. A [`LazySlot`] so the slot has
    /// no drop glue — see [`crate::lazy_slot`].
    static INBOX: LazySlot<Arc<CarrierInbox>> = const { LazySlot::new() };
}

/// Everything pushed on an inbox, under one lock.
///
/// One mutex for every queue: a park tests the whole inbox for emptiness, and a
/// queue behind its own lock could take a push between that test and the park
/// — the lost wakeup [`CarrierInbox::wait`] exists to prevent.
struct Queues {
    /// Handles whose outcome is published and waiting to be filed. Kicked
    /// exactly once per handoff, which keeps `outstanding` exact: the drain
    /// counts one settle per entry.
    kicked: Vec<i64>,
    /// Results of tasks a peer ran on this carrier's behalf, in the order they
    /// were posted. Taken whole by [`CarrierInbox::take_loans`].
    loans: VecDeque<Loan>,
    /// Handles a peer was told to wake whose block is in this carrier's table.
    /// Taken whole by [`CarrierInbox::take_woken`]; a duplicate costs one lookup
    /// that finds the row already runnable.
    woken: Vec<i64>,
    /// A primitive a plain frame waits on was released, or a filed OS thread
    /// ended. A flag, not a queue: the thread re-tests everything on waking.
    look_again: bool,
    /// The way to end this thread's wait on its event queue, present only while
    /// [`CarrierInbox::park_in_reactor`] is inside that wait. A producer that
    /// finds it notifies it, since the condvar cannot reach a thread blocked in
    /// the kernel.
    reactor: Option<ReactorNotifier>,
}

impl Queues {
    /// Whether anything is waiting for the carrier, a nudge included.
    fn has_arrived(&self) -> bool {
        self.look_again
            || !self.kicked.is_empty()
            || !self.loans.is_empty()
            || !self.woken.is_empty()
    }

    /// End the park this inbox's thread is in, whichever it is in: `parked` is
    /// the condvar it may be waiting on and [`Self::reactor`] the event queue.
    /// Called by every producer with the lock held.
    fn signal(&self, parked: &Condvar) {
        parked.notify_one();
        if let Some(reactor) = &self.reactor {
            reactor.notify();
        }
    }
}

/// What has been pushed on one carrier's inbox, and the park that waits on it.
pub(crate) struct CarrierInbox {
    /// The three queues and the nudge flag.
    queues: Mutex<Queues>,
    /// Notified by every producer with the queues' lock held.
    arrived: Condvar,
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
    pub(crate) fn waiting(&self) -> Waiting<'_> {
        self.waiting.fetch_add(1, Ordering::Relaxed);
        Waiting(self)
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

    /// Whether something already arrived, consuming a nudge as [`Self::wait`]
    /// does — the look a park that does not wait on this inbox takes first, so
    /// what landed before it is not slept through.
    pub(crate) fn take_arrival(&self) -> bool {
        let mut queues = self.queues.lock();
        let arrived = queues.has_arrived();
        queues.look_again = false;
        arrived
    }

    /// Park until something arrives or `timeout` elapses. Returns at once when
    /// one already has, so an entry that landed before the park began costs
    /// nothing beyond the check.
    ///
    /// The emptiness test and the park share the producers' lock, so a push
    /// lands before the test or after the wait releases it. The test covers
    /// every queue and the nudge, or the park would sleep with work in hand.
    ///
    /// A nudge is consumed by the park it ends: the frame it was for re-tests
    /// its primitive next.
    pub(crate) fn wait(&self, timeout: Duration) {
        let mut queues = self.queues.lock();
        if !queues.has_arrived() {
            self.arrived.wait_for(&mut queues, timeout);
        }
        queues.look_again = false;
    }

    /// [`Self::wait`] for a thread whose park is `park`, a block on the event
    /// queue: the same rule, with the wake carried across the kernel instead of
    /// a condvar.
    ///
    /// The notifier is installed under the lock after the emptiness look, so a
    /// producer either stops the park or finds the notifier, and a notify sent
    /// before `park` blocks makes it return at once. It is dropped when the
    /// park ends: held across parks, it could name a replaced queue. `park`
    /// runs without the lock, which a producer needs to end it.
    pub(crate) fn park_in_reactor(&self, park: impl FnOnce()) {
        {
            let mut queues = self.queues.lock();
            if queues.has_arrived() {
                queues.look_again = false;
                return;
            }
            queues.reactor = ReactorNotifier::current();
        }
        park();
        let spent = {
            let mut queues = self.queues.lock();
            queues.look_again = false;
            queues.reactor.take()
        };
        drop(spent);
    }
}

/// A wait registered on a primitive, counted on its thread's inbox for the
/// guard's lifetime — see [`CarrierInbox::waiting`].
pub(crate) struct Waiting<'a>(&'a CarrierInbox);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.waiting.fetch_sub(1, Ordering::Relaxed);
    }
}

/// This thread's inbox, built on first use.
///
/// The closure form rather than a returned `Arc`, so no caller clones one it
/// does not need.
fn with_inbox<R>(f: impl FnOnce(&Arc<CarrierInbox>) -> R) -> R {
    INBOX.with(|slot| slot.with(|| Arc::new(CarrierInbox::new()), |inbox| f(&*inbox)))
}

/// This thread's inbox, cloning the `Arc` for whatever must reach the thread
/// later: a handoff's job, a frame's waiter, the end of a thread it filed.
pub(crate) fn current_inbox() -> Arc<CarrierInbox> {
    with_inbox(Arc::clone)
}

/// Adopt `inbox` as this thread's, and return the one it is using.
///
/// The registry routes results to the inbox it names, so the thread must drain
/// that one. A thread that already has an inbox keeps it and the argument is
/// drained by nobody — why a peer installs before anything can build one.
pub(crate) fn install(inbox: Arc<CarrierInbox>) -> Arc<CarrierInbox> {
    INBOX.with(|slot| slot.with(|| Arc::clone(&inbox), |current| Arc::clone(&*current)))
}

/// Run `f` against this thread's inbox **if it has one**, without building it.
/// `None` on a carrier that has never submitted a handoff, which is the answer
/// [`crate::coro_scheduler::idle_park::park_with_cap`] needs: an inbox nobody submitted to
/// has nothing to wake it.
pub(crate) fn with_existing_inbox<R>(f: impl FnOnce(&Arc<CarrierInbox>) -> R) -> Option<R> {
    INBOX.with(|slot| slot.with_existing(|inbox| f(&*inbox)))
}

/// Release this thread's inbox.
///
/// Called at the end of a thread the runtime spawned: a [`LazySlot`] releases
/// nothing on its own. A job still running holds its own `Arc`.
pub(crate) fn teardown() {
    INBOX.with(|slot| slot.clear());
}

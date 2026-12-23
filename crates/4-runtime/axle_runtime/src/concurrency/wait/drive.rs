//! The wait itself: a task parks on the primitive's list, a plain frame
//! registers its thread's inbox on the list and drives its thread's loop
//! between two looks at the predicate, and a coroutine registers its handle and
//! yields, looking again at its next resume.

use crate::carrier::run_step;
use crate::coro_scheduler::{park_idle, park_idle_until};
use crate::inbox;
use crate::os_time::Monotonic;
use crate::resume_cells::{NOT_RESUMING, PARKED_ON_WAIT_LIST, PARK_DEP, RESUMING};
use crate::sync::Mutex;
use crate::task::tcb::current_task_handle;
use crate::task_side::park_waiting;
use crate::thread::file_into_tasks;

use super::list::Waiter;
use super::WaitList;

/// One answer of a primitive's predicate, and of a `poll_*` wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Poll<T> {
    /// The wait is over, with this value.
    Ready(T),
    /// Not yet.
    Pending,
}

/// Wait until `poll`, run under `state`'s lock, answers [`Poll::Ready`].
///
/// `waiters` names the list inside the state a waiter registers on. A waiter
/// that becomes ready takes itself off it, so it never outlives the wait it was
/// registered for and a release never spends its wake on one that stopped
/// waiting.
///
/// The first look is taken before any waiter identity is built: a primitive
/// that answers at once costs one critical section, and a frame's inbox is
/// reached only by a wait that has to happen.
pub(crate) fn wait_until<S, T>(
    state: &Mutex<S>,
    waiters: fn(&mut S) -> &mut WaitList,
    mut poll: impl FnMut(&mut S) -> Poll<T>,
) -> T {
    let first = poll(&mut *state.lock());
    if let Poll::Ready(value) = first {
        return value;
    }
    match current_task_handle() {
        Some(handle) => {
            let home = inbox::current_inbox();
            // Counted on the inbox the release posts its wake to, so the thread
            // that idles with this task parked waits there and not on a tick.
            let _counted = home.waiting();
            let me = Waiter::Handle {
                handle,
                home: home.clone(),
            };
            // Nothing of this thread runs between the registration and the
            // carrier filing the task back, so no wake finds the handle absent.
            wait_registered(state, waiters, poll, &me, park_waiting)
        }
        None => {
            // A plain frame parks on its thread's inbox, which the release
            // nudges; between two looks it runs a step of its thread's loop, so
            // a task of its own carrier makes the progress it may be waiting for.
            let own = inbox::current_inbox();
            let _counted = own.waiting();
            let me = Waiter::Frame(own.clone());
            wait_registered(state, waiters, poll, &me, || {
                if !run_step() {
                    park_idle();
                }
            })
        }
    }
}

/// The wait of a coroutine's resume: one look at `poll` under `state`'s lock,
/// and on not-yet the coroutine registered on `waiters` in the same critical
/// section, its resume told to yield parked there ([`PARKED_ON_WAIT_LIST`]).
///
/// A resume cannot park its stack, so the loop of [`wait_registered`] is split
/// across resumes: the release's wake makes the coroutine runnable, and its
/// next resume calls here again, which takes it off the list once ready — a
/// resume that came for another reason must not leave its entry to spend a
/// wake owed to someone else. The look and the registration are still one
/// critical section, so no release falls between them.
///
/// A frame that is no coroutine's resume has nothing to yield to: it waits in
/// place through [`wait_until`], and the answer is always ready.
///
/// The one door behind every primitive's `poll_*` form — the verb a state
/// machine calls where its natural body calls the waiting one.
pub(crate) fn poll_or_park<S, T>(
    state: &Mutex<S>,
    waiters: fn(&mut S) -> &mut WaitList,
    mut poll: impl FnMut(&mut S) -> Poll<T>,
) -> Poll<T> {
    let handle = match RESUMING.with(|resuming| resuming.get()) {
        NOT_RESUMING => return Poll::Ready(wait_until(state, waiters, poll)),
        coroutine => coroutine,
    };
    let me = Waiter::Handle {
        handle,
        home: inbox::current_inbox(),
    };
    let mut guard = state.lock();
    match poll(&mut *guard) {
        Poll::Ready(value) => {
            waiters(&mut guard).remove(&me);
            Poll::Ready(value)
        }
        Poll::Pending => {
            waiters(&mut guard).push(&me);
            PARK_DEP.with(|dependency| dependency.set(PARKED_ON_WAIT_LIST));
            Poll::Pending
        }
    }
}

/// [`poll_or_park`] with a deadline: `Ready(Some)` once `poll` is ready,
/// `Ready(None)` once `deadline` has passed first.
///
/// While it answers [`Poll::Pending`] the coroutine is owed a wake by the
/// primitive's release and by the deadline; the answer that ends the wait takes
/// both back.
pub(crate) fn poll_or_park_until<S, T>(
    state: &Mutex<S>,
    waiters: fn(&mut S) -> &mut WaitList,
    deadline: Monotonic,
    mut poll: impl FnMut(&mut S) -> Poll<T>,
) -> Poll<Option<T>> {
    let machine = match RESUMING.with(|resuming| resuming.get()) {
        NOT_RESUMING => return Poll::Ready(wait_until_deadline(state, waiters, deadline, poll)),
        coroutine => coroutine,
    };
    let answer = poll_or_park(state, waiters, |state| match poll(state) {
        Poll::Ready(value) => Poll::Ready(Some(value)),
        Poll::Pending if Monotonic::now() >= deadline => Poll::Ready(None),
        Poll::Pending => Poll::Pending,
    });
    file_into_tasks(|table| match answer {
        Poll::Ready(_) => table.forget_wake_at(deadline, machine),
        Poll::Pending => table.wake_at(deadline, machine),
    });
    answer
}

/// The loop both waiters share: look under the lock, register `me` if the
/// answer is not yet, release the lock, then `park`. The registration and the
/// look are one critical section, so a release either lands before the look —
/// and the look sees it — or after the registration, and wakes `me`.
fn wait_registered<S, T>(
    state: &Mutex<S>,
    waiters: fn(&mut S) -> &mut WaitList,
    mut poll: impl FnMut(&mut S) -> Poll<T>,
    me: &Waiter,
    mut park: impl FnMut(),
) -> T {
    loop {
        {
            let mut guard = state.lock();
            if let Poll::Ready(value) = poll(&mut *guard) {
                waiters(&mut guard).remove(me);
                return value;
            }
            waiters(&mut guard).push(me);
        }
        park();
    }
}

/// [`wait_until`], after a bounded spin while `worth_spinning` answers that the
/// primitive's holder may be running on another thread.
///
/// A critical section on another carrier usually ends sooner than a park and
/// the cross-thread wake that ends it, so a waiter that looks again a few times
/// first mostly never parks, and the release owes nobody a wake. The spin stops
/// once the holder is on this thread — it cannot run while this frame spins —
/// and after [`SPIN_ROUNDS`] doubling pauses, so a holder parked inside its
/// section costs a waiter a bounded delay, never a busy carrier.
pub(crate) fn wait_until_spinning<S, T>(
    state: &Mutex<S>,
    waiters: fn(&mut S) -> &mut WaitList,
    worth_spinning: fn(&S) -> bool,
    mut poll: impl FnMut(&mut S) -> Poll<T>,
) -> T {
    let mut pauses: u32 = 1;
    for _ in 0..SPIN_ROUNDS {
        {
            let mut guard = state.lock();
            if let Poll::Ready(value) = poll(&mut *guard) {
                return value;
            }
            if !worth_spinning(&guard) {
                break;
            }
        }
        for _ in 0..pauses {
            core::hint::spin_loop();
        }
        pauses = pauses.saturating_mul(2);
    }
    wait_until(state, waiters, poll)
}

/// How many looks a spinning waiter takes before it parks. A design bound: the
/// pauses double, so the last round dominates and the whole spin stays shorter
/// than the park it tries to save.
const SPIN_ROUNDS: u32 = 6;

/// [`wait_until`] with a deadline: `Some` once `poll` is ready, `None` once
/// `deadline` has passed first.
///
/// Both waiters register on the list, so a release reaches either as it
/// happens. A plain frame parks no longer than the deadline. A task parks on
/// the primitive and is owed a wake at the deadline as well
/// ([`crate::task_table::TaskTable::wake_at`]), whichever comes first.
pub(crate) fn wait_until_deadline<S, T>(
    state: &Mutex<S>,
    waiters: fn(&mut S) -> &mut WaitList,
    deadline: Monotonic,
    mut poll: impl FnMut(&mut S) -> Poll<T>,
) -> Option<T> {
    let first = poll(&mut *state.lock());
    if let Poll::Ready(value) = first {
        return Some(value);
    }
    match current_task_handle() {
        Some(handle) => {
            let home = inbox::current_inbox();
            let _counted = home.waiting();
            let me = Waiter::Handle {
                handle,
                home: home.clone(),
            };
            // Registered on the deadline before the switch, for the reason the
            // list registration is: nothing of this thread runs between the two
            // and the carrier filing this task back.
            let answer = wait_registered_until(state, waiters, deadline, poll, &me, || {
                file_into_tasks(|t| t.wake_at(deadline, handle));
                park_waiting();
            });
            file_into_tasks(|t| t.forget_wake_at(deadline, handle));
            answer
        }
        None => {
            let own = inbox::current_inbox();
            let _counted = own.waiting();
            // The list holds its own reference to the inbox the release nudges.
            let me = Waiter::Frame(own.clone());
            wait_registered_until(state, waiters, deadline, poll, &me, || {
                if !run_step() {
                    park_idle_until(deadline);
                }
            })
        }
    }
}

/// [`wait_registered`]'s loop with the deadline read in the same critical
/// section as the predicate, so the answer "ran out of time" is never given to
/// a wait a release had already satisfied.
fn wait_registered_until<S, T>(
    state: &Mutex<S>,
    waiters: fn(&mut S) -> &mut WaitList,
    deadline: Monotonic,
    mut poll: impl FnMut(&mut S) -> Poll<T>,
    me: &Waiter,
    mut park: impl FnMut(),
) -> Option<T> {
    loop {
        {
            let mut guard = state.lock();
            if let Poll::Ready(value) = poll(&mut *guard) {
                waiters(&mut guard).remove(me);
                return Some(value);
            }
            if Monotonic::now() >= deadline {
                waiters(&mut guard).remove(me);
                return None;
            }
            waiters(&mut guard).push(me);
        }
        park();
    }
}

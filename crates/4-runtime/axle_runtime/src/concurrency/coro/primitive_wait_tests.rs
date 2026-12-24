//! A machine's wait on a primitive, under every order its looks, its wake, its
//! consumer and its cancel can take.
//!
//! The look is a counter or a real primitive, so a test states how many looks
//! a wait costs, what it settles with, and that whatever the look holds is
//! given back exactly once on each path the wait can end by.

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::time::Duration;

use crate::coro::consume::{axle_coro_cancel, try_consume_raw, ConsumeRaw};
use crate::coro::{is_settled, PARK_DEP, RESUMING};
use crate::marshal::AxleException;
use crate::os_time::Monotonic;
use crate::resume_cells::{NOT_RESUMING, NO_DEPENDENCY, PARKED_ON_WAIT_LIST};
use crate::thread::with_tasks;
use crate::wait::{Poll, TaskLatch, TaskLock, TaskSemaphore};

use super::primitive_wait::{look_at, register_wait};

/// What the waits of these tests settle with.
const RESULT: i64 = 42;
/// The machine the tests say is being resumed.
const MACHINE: i64 = 9_001;
/// The most refusals a look gives before it answers.
const REFUSALS: usize = 5;
const A_MOMENT: Duration = Duration::from_millis(3);
const A_LONG_TIME: Duration = Duration::from_secs(600);

/// A look that refuses `refusals` times and then answers [`RESULT`], and what
/// it was asked and gave back.
struct Counted {
    looks: Rc<Cell<usize>>,
    /// Shared by the look alone: `1` once the wait has let go of it.
    held: Rc<()>,
}

fn counted_wait(refusals: usize) -> (i64, Counted) {
    let looks = Rc::new(Cell::new(0));
    let held = Rc::new(());
    let (seen, kept) = (Rc::clone(&looks), Rc::clone(&held));
    let handle = register_wait(move || {
        let _keeps_its_share = &kept;
        seen.set(seen.get() + 1);
        (seen.get() > refusals).then_some(RESULT)
    });
    (handle, Counted { looks, held })
}

impl Counted {
    fn looks(&self) -> usize {
        self.looks.get()
    }

    fn is_given_back(&self) -> bool {
        Rc::strong_count(&self.held) == 1
    }
}

/// Run `body` as the resume of `machine`, and answer what it says it yields on.
fn resumed_as<T>(machine: i64, body: impl FnOnce() -> T) -> (T, i64) {
    let outer = RESUMING.with(|resuming| resuming.replace(machine));
    let outer_dependency = PARK_DEP.with(|dependency| dependency.replace(NO_DEPENDENCY));
    let answer = body();
    let dependency = PARK_DEP.with(|dependency| dependency.replace(outer_dependency));
    RESUMING.with(|resuming| resuming.set(outer));
    (answer, dependency)
}

fn has_a_row(handle: i64) -> bool {
    with_tasks(|table| table.get(&handle).is_some()).unwrap_or(false)
}

fn value_of(answer: ConsumeRaw) -> Option<i64> {
    match answer {
        ConsumeRaw::Value(value) => Some(value),
        ConsumeRaw::Exception(_)
        | ConsumeRaw::Pending
        | ConsumeRaw::Missing
        | ConsumeRaw::WrongVerb
        | ConsumeRaw::OwnHandle => None,
    }
}

#[test]
fn test_register_wait_does_not_look() {
    let (handle, wait) = counted_wait(0);
    assert_eq!(wait.looks(), 0);
    assert!(has_a_row(handle));
    // SAFETY: the handle was minted above on this thread.
    unsafe { axle_coro_cancel(handle) };
}

/// One look a guard, whatever the number it takes, and none once it answered.
#[test]
fn test_is_settled_takes_one_look_a_call_until_the_wait_ends() {
    for refusals in 0..=REFUSALS {
        let (handle, wait) = counted_wait(refusals);
        for asked in 1..=refusals {
            assert!(!is_settled(handle), "{asked} of {refusals}");
            assert_eq!(wait.looks(), asked);
            assert!(!wait.is_given_back(), "a wait that goes on keeps its share");
        }
        assert!(is_settled(handle));
        assert!(wait.is_given_back(), "a wait that ended lets go at once");
        assert!(is_settled(handle), "a settled wait stays settled");
        assert_eq!(wait.looks(), refusals + 1, "and is not looked at again");
        assert_eq!(value_of(try_consume_raw(handle)), Some(RESULT));
        assert!(!has_a_row(handle));
    }
}

/// A cancel gives the share back however far the wait had gone, and asks the
/// primitive nothing.
#[test]
fn test_cancel_gives_the_look_back_wherever_the_wait_stands() {
    for asked in 0..=REFUSALS {
        let (handle, wait) = counted_wait(REFUSALS);
        for _ in 0..asked {
            assert!(!is_settled(handle));
        }
        // SAFETY: the handle was minted above on this thread.
        unsafe { axle_coro_cancel(handle) };
        assert!(wait.is_given_back(), "cancelled after {asked} looks");
        assert_eq!(wait.looks(), asked);
        assert!(!has_a_row(handle));
    }
}

/// Waits settle in any order: each row carries its own look.
#[test]
fn test_waits_registered_together_are_looked_at_apart() {
    let waits: Vec<(i64, Counted)> = (0..=REFUSALS).map(counted_wait).collect();
    for round in 0..=REFUSALS {
        for (refusals, (handle, _)) in waits.iter().enumerate() {
            assert_eq!(is_settled(*handle), refusals <= round);
        }
    }
    for (handle, wait) in waits.iter().rev() {
        assert!(wait.is_given_back());
        assert_eq!(value_of(try_consume_raw(*handle)), Some(RESULT));
    }
}

/// The look runs with the table released: it may file waits, settle them and
/// cancel them without finding the table borrowed.
#[test]
fn test_a_look_may_use_the_table() {
    let outer = register_wait(|| {
        let (settled, inner) = counted_wait(0);
        assert!(is_settled(settled));
        assert_eq!(value_of(try_consume_raw(settled)), Some(RESULT));
        let (dropped, given_up) = counted_wait(REFUSALS);
        // SAFETY: the handle was minted above on this thread.
        unsafe { axle_coro_cancel(dropped) };
        (inner.is_given_back() && given_up.is_given_back()).then_some(RESULT)
    });
    assert!(is_settled(outer));
    assert_eq!(value_of(try_consume_raw(outer)), Some(RESULT));
}

/// The row is out of the table while its look runs, so a look that asks after
/// its own handle finds nothing to look at and does not recurse.
#[test]
fn test_a_look_that_asks_after_itself_does_not_recurse() {
    let own = Rc::new(Cell::new(0));
    let named = Rc::clone(&own);
    let depth = Rc::new(Cell::new(0));
    let entered = Rc::clone(&depth);
    let handle = register_wait(move || {
        entered.set(entered.get() + 1);
        assert!(look_at(named.get()), "no row, nothing to wait for");
        Some(RESULT)
    });
    own.set(handle);
    assert!(is_settled(handle));
    assert_eq!(depth.get(), 1);
    assert_eq!(value_of(try_consume_raw(handle)), Some(RESULT));
}

#[test]
fn test_look_at_what_names_no_wait_answers_settled() {
    const NEVER_MINTED: i64 = i64::MAX - 1;
    assert!(look_at(NEVER_MINTED));
    let ready = crate::coro::register_ready(RESULT);
    assert!(look_at(ready));
    assert_eq!(value_of(try_consume_raw(ready)), Some(RESULT));
}

/// What a look raises is the consumer's, and is not left armed on the thread
/// that looked.
#[test]
fn test_a_look_that_raises_hands_the_exception_to_its_consumer() {
    let handle = register_wait(|| {
        AxleException::raise("InterruptedException", "closed under the wait");
        Some(0)
    });
    assert!(is_settled(handle));
    // SAFETY: the take only reads this thread's own slot.
    let armed = unsafe { crate::exception::axle_take_exception() };
    assert!(armed.is_null(), "the look's thread carries nothing pending");
    assert!(matches!(try_consume_raw(handle), ConsumeRaw::Exception(_)));
    AxleException::reset_last_raised();
}

/// Inside a resume a refused look leaves the machine on the primitive's list,
/// and the guard's own dependency does not write over it.
#[test]
fn test_a_refused_look_in_a_resume_parks_on_the_primitive() {
    let latch = Rc::new(TaskLatch::new(1));
    let shared = Rc::clone(&latch);
    let handle = register_wait(move || match shared.poll_wait() {
        Poll::Pending => None,
        Poll::Ready(_) => Some(RESULT),
    });
    let (settled, dependency) =
        // SAFETY: the handle was minted above on this thread.
        resumed_as(MACHINE, || unsafe { crate::coro::axle_coro_is_done(handle) });
    assert!(!settled);
    assert_eq!(dependency, PARKED_ON_WAIT_LIST);
    assert_eq!(latch.registered_waiters(), 1);

    latch.count_down();
    let (settled, _) = resumed_as(MACHINE, || is_settled(handle));
    assert!(settled);
    assert_eq!(latch.registered_waiters(), 0, "the wait left the list");
    assert_eq!(value_of(try_consume_raw(handle)), Some(RESULT));
}

/// Off a resume there is nothing to yield to: the look waits in place, and the
/// first one answers.
#[test]
fn test_a_look_on_a_plain_frame_answers_at_once() {
    assert_eq!(RESUMING.with(|resuming| resuming.get()), NOT_RESUMING);
    let permits = TaskSemaphore::new(1);
    let handle = register_wait(move || match permits.poll_acquire() {
        Poll::Pending => None,
        Poll::Ready(_) => Some(RESULT),
    });
    assert_eq!(value_of(try_consume_raw(handle)), Some(RESULT));
}

/// A timed wait against every state its latch and its deadline can be in: an
/// open latch wins over a deadline already past, as it does for a thread.
#[test]
fn test_poll_wait_until_over_every_latch_and_deadline() {
    let now = Monotonic::now();
    let past = now;
    let far = now.saturating_add(A_LONG_TIME);
    for (count, closed, deadline, expected) in [
        (0, false, past, Poll::Ready(Ok(true))),
        (0, false, far, Poll::Ready(Ok(true))),
        (-3, false, past, Poll::Ready(Ok(true))),
        (0, true, far, Poll::Ready(Ok(true))),
        (1, false, past, Poll::Ready(Ok(false))),
        (1, false, far, Poll::Pending),
        (1, true, past, Poll::Ready(Err(crate::wait::Closed))),
        (1, true, far, Poll::Ready(Err(crate::wait::Closed))),
    ] {
        let latch = TaskLatch::new(count);
        if closed {
            latch.close();
        }
        let (answer, _) = resumed_as(MACHINE, || latch.poll_wait_until(deadline));
        assert_eq!(answer, expected, "count {count}, closed {closed}");
        let registered = usize::from(expected == Poll::Pending);
        assert_eq!(latch.registered_waiters(), registered);
        latch.close();
        let _ = resumed_as(MACHINE, || latch.poll_wait_until(deadline));
        assert!(!owes_a_wake(), "an ended wait owes no wake");
    }
}

fn owes_a_wake() -> bool {
    with_tasks(|table| table.owes_wakes()).unwrap_or(false)
}

/// The instant is fixed when the wait begins: a resume that came for another
/// reason does not start it over.
#[test]
fn test_poll_wait_until_keeps_its_deadline_across_resumes() {
    let latch = TaskLatch::new(1);
    let deadline = Monotonic::now().saturating_add(A_MOMENT);
    let mut resumes = 0;
    let answer = loop {
        resumes += 1;
        let (answer, dependency) = resumed_as(MACHINE, || latch.poll_wait_until(deadline));
        if answer != Poll::Pending {
            break answer;
        }
        assert_eq!(dependency, PARKED_ON_WAIT_LIST);
        assert_eq!(
            latch.registered_waiters(),
            1,
            "registered once however often it looks"
        );
        assert!(owes_a_wake());
        std::thread::sleep(A_MOMENT / 4);
    };
    assert_eq!(answer, Poll::Ready(Ok(false)));
    assert!(resumes > 1);
    assert_eq!(latch.registered_waiters(), 0);
    assert!(!owes_a_wake());
}

/// Two machines on one lock: the second is refused, and let in by the release,
/// for every order they first look in.
#[test]
fn test_two_machines_take_turns_on_a_lock() {
    const OTHER: i64 = MACHINE + 1;
    for (first, second) in [(MACHINE, OTHER), (OTHER, MACHINE)] {
        let lock = TaskLock::new();
        let order = RefCell::new(Vec::new());
        let look = |machine| {
            let (answer, _) = resumed_as(machine, || lock.poll_lock());
            if answer != Poll::Pending {
                order.borrow_mut().push(machine);
            }
            answer
        };
        assert_eq!(look(first), Poll::Ready(Ok(())));
        assert_eq!(look(second), Poll::Pending);
        assert_eq!(look(second), Poll::Pending, "a second look changes nothing");
        let (released, _) = resumed_as(first, || lock.unlock().is_ok());
        assert!(released);
        assert_eq!(look(second), Poll::Ready(Ok(())));
        let (released, _) = resumed_as(second, || lock.unlock().is_ok());
        assert!(released);
        assert!(!lock.is_locked());
        assert_eq!(*order.borrow(), [first, second]);
    }
}

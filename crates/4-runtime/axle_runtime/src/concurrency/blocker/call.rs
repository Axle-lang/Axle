//! A blocking foreign call, written once and waited on by any frame.
//!
//! The call is two halves: the `work`, which runs on a pool worker, and the
//! `finish`, which runs back on the caller's thread and may touch what never
//! left it — a buffer of the caller, a handle table, the exception slot. A
//! frame with a stack waits for both in place; a machine awaits a
//! `Future`, and the same `finish` runs at its next look.
//!
//! Entry: a `work` that owns all it reads. Exit: the `finish` has run once with
//! the work's value, or with none when the work raised, the raise then armed on
//! the caller's thread; a wait given up runs no `finish`.

use alloc::sync::Arc;

use crate::carrier::axle_await;
use crate::coro::consume::axle_coro_cancel;
use crate::coro::OffloadOutcome;
use crate::coro::{is_resuming, is_settled, register_wait, yield_on};
use crate::exception::take_pending_exception_pair;
use crate::marshal::AxleString;
use crate::sync::Mutex;

use super::handoff::{hand_off_blocking, submit};

/// A blocking call ready to run: what a worker does, and what its caller makes
/// of the answer.
#[must_use = "a call that is neither waited on nor awaited never runs"]
pub struct BlockingCall<W, F> {
    /// Runs on a worker; owns everything it reads.
    pub work: W,
    /// Runs on the calling thread, with the work's value or with none when the
    /// work raised.
    pub finish: F,
}

impl<W, F> BlockingCall<W, F> {
    /// Wait for the call on this frame's stack.
    pub fn wait<T, R>(self) -> R
    where
        T: Send + 'static,
        W: FnOnce() -> T + Send + 'static,
        F: FnOnce(Option<T>) -> R,
    {
        (self.finish)(hand_off_blocking(self.work))
    }

    /// Start the call and answer the `Future` a machine awaits for its result.
    pub fn future<T, R>(self) -> i64
    where
        T: Send + 'static,
        W: FnOnce() -> T + Send + 'static,
        F: FnOnce(Option<T>) -> R + 'static,
        R: FutureWord,
    {
        let running = RunningCall::start(self.work);
        let mut finish = Some(self.finish);
        register_wait(move || {
            if !running.is_over() {
                return None;
            }
            let answered = running.take();
            finish.take().map(|finish| finish(answered).into_word())
        })
    }
}

/// A call a worker is running, and where it leaves its value.
struct RunningCall<T> {
    handoff: i64,
    value: Arc<Mutex<Option<T>>>,
}

impl<T: Send + 'static> RunningCall<T> {
    fn start(work: impl FnOnce() -> T + Send + 'static) -> Self {
        let value = Arc::new(Mutex::new(None));
        Self {
            handoff: submit(leaving_its_value(work, Arc::clone(&value))),
            value,
        }
    }
}

impl<T> RunningCall<T> {
    /// Whether the worker has answered. A machine being resumed is told where
    /// it will be woken; any other frame waits here.
    fn is_over(&self) -> bool {
        if is_settled(self.handoff) || !is_resuming() {
            return true;
        }
        yield_on(self.handoff);
        false
    }

    /// The worker's value, or none with its raise armed on this thread.
    fn take(&self) -> Option<T> {
        // SAFETY: the handle was minted by `submit` on this thread, and this is
        // the one consume it gets: the wait that asks is over with it.
        unsafe { axle_await(self.handoff) };
        self.value.lock().take()
    }
}

impl<T> Drop for RunningCall<T> {
    /// Give the hand-off up: a machine torn down mid-wait leaves the worker to
    /// finish for nobody. Consumed already, the handle names no row.
    fn drop(&mut self) {
        // SAFETY: a cancel reads this thread's table and accepts any handle.
        unsafe { axle_coro_cancel(self.handoff) };
    }
}

/// The job a worker runs for `work`: its value goes to `left`, and its raise,
/// which belongs to the caller, into the outcome.
///
/// The value rides beside the outcome and never in its widened result, which a
/// consumer drops when the outcome is an error.
pub(super) fn leaving_its_value<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    left: Arc<Mutex<Option<T>>>,
) -> impl FnOnce() -> OffloadOutcome + Send + 'static {
    move || {
        let value = work();
        // SAFETY: takes this worker thread's own exception slot.
        match unsafe { take_pending_exception_pair() } {
            Some((class, message)) => OffloadOutcome::err(&class, message),
            None => {
                *left.lock() = Some(value);
                OffloadOutcome::ok(0)
            }
        }
    }
}

/// A native's result as the one word a `Future` settles with.
pub trait FutureWord {
    /// The word the awaiting frame narrows back to the native's type.
    fn into_word(self) -> i64;
}

impl FutureWord for () {
    fn into_word(self) -> i64 {
        0
    }
}

impl FutureWord for bool {
    fn into_word(self) -> i64 {
        i64::from(self)
    }
}

impl FutureWord for i32 {
    fn into_word(self) -> i64 {
        i64::from(self)
    }
}

impl FutureWord for i64 {
    fn into_word(self) -> i64 {
        self
    }
}

impl FutureWord for AxleString {
    fn into_word(self) -> i64 {
        self.into_raw_i64()
    }
}

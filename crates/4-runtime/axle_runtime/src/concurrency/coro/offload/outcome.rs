//! What a blocking offload produces, and the slot its worker publishes into.
//!
//! Entry: a job's closure builds an [`OffloadOutcome`], naming through its
//! constructor whether the `i64` it carries is a scalar or an owned pointer —
//! the two are indistinguishable afterwards, and the job site is the only
//! place that knows. Exit: exactly one of `await` (which takes the outcome) or
//! the slot's own `Drop` (which releases it) reaches the payload, which is what
//! makes a cancelled offload neither leak nor double-free.

use axle_common::lang::exception_name as exception_class_name;

use crate::coro::types::{ResultDrop, StashedException};
use crate::coro_scheduler::capture_pending;
use crate::marshal;
use crate::sync::Mutex;

/// What a blocking offload produced. Errors carry the exception class +
/// message so the consuming thread can raise them — the offload thread's own
/// exception slot dies with its TLS.
///
/// `result` is a **widened** value, exactly like [`TaskEntry::Done`]'s: an
/// `i64` that may be a scalar or an owned pointer, and Rust cannot tell which.
/// `error`'s `String`s free themselves; `result` does not, so the outcome
/// carries how to release it. Whoever builds one says which it is by choosing
/// the constructor — see [`Self::ok`] and [`Self::ok_string`].
pub struct OffloadOutcome {
    /// The widened value the job produced; `0` for an error outcome.
    pub result: i64,
    /// The exception class and message the consuming `await` raises, when the
    /// job failed.
    pub error: Option<(String, String)>,
    /// How `result` must be released if nothing consumes it. Read only by
    /// [`OffloadSlot`]'s `Drop`; a normal `await` takes the outcome and hands
    /// the value to the program, which owns it from there.
    pub(crate) result_drop: ResultDrop,
}

impl OffloadOutcome {
    /// Successful outcome carrying a **plain scalar** `result` — a count, a
    /// status, a zero. Nothing to release.
    ///
    /// A job handing out an owned pointer must use [`Self::ok_string`] instead,
    /// or the buffer leaks whenever the future is cancelled rather than awaited.
    pub fn ok(result: i64) -> Self {
        Self {
            result,
            error: None,
            result_drop: ResultDrop::None,
        }
    }

    /// Successful outcome whose `result` is an **owned `AxleString` pointer**
    /// (`AxleString::into_raw_i64`) — the shape `Future<string>` offloads
    /// return.
    ///
    /// Separate constructor rather than a flag, because the two cases are not
    /// distinguishable from the `i64` and the job site is the only place that
    /// knows: naming it there is what keeps the release honest.
    pub fn ok_string(result: i64) -> Self {
        Self {
            result,
            error: None,
            result_drop: ResultDrop::String,
        }
    }

    /// Failed outcome: the consuming `await` will raise `class` with `message`.
    pub fn err(class: &str, message: String) -> Self {
        Self {
            result: 0,
            error: Some((class.to_string(), message)),
            result_drop: ResultDrop::None,
        }
    }

    /// The outcome of a call the full queue refused: the class the blocking verbs declare, so
    /// the `catch` a program already wrote around one reads it.
    pub(super) fn refused_by_a_full_queue() -> Self {
        Self::err(
            exception_class_name::IO_EXCEPTION,
            "too many blocking calls are waiting for a worker".to_string(),
        )
    }

    /// The three parts a settled row wants from a published outcome: the
    /// widened result, the exception to re-raise on the consuming thread, and
    /// how `result` must be released if nothing consumes it.
    ///
    /// The raise is armed and captured **here**, on the consuming thread, since
    /// the worker's slot died with its TLS. Both consumers share it: `await` and
    /// the handoff's drain.
    pub(crate) fn into_parts(self) -> (i64, Option<StashedException>, ResultDrop) {
        match self.error {
            Some((class, message)) => {
                marshal::raise(&class, &message);
                (self.result, capture_pending(), self.result_drop)
            }
            None => (self.result, None, self.result_drop),
        }
    }
}

/// One job's completion slot: `None` until its worker publishes, `Some`
/// exactly once thereafter — a slot is written at most once, never rerun.
/// Shared between the submitting [`register_offload`] call (filed on
/// [`TaskEntry::Offload`]) and the pool worker that eventually completes it.
pub struct OffloadSlot {
    result: Mutex<Option<OffloadOutcome>>,
}

impl OffloadSlot {
    /// An empty slot. `pub(crate)` because the handoff's door
    /// ([`crate::blocker::handoff::submit`]) mints one too.
    pub(crate) fn new() -> Self {
        Self {
            result: Mutex::new(None),
        }
    }

    /// Publish this job's outcome — the write half of the write-once
    /// contract, and the only one. The worker owns it; nothing else writes.
    pub(super) fn publish(&self, outcome: OffloadOutcome) {
        *self.result.lock() = Some(outcome);
    }

    /// Non-consuming readiness peek — `axle_coro_is_done` and the
    /// consume path may call this any number of times before taking.
    pub(crate) fn is_finished(&self) -> bool {
        self.result.lock().is_some()
    }

    /// Take the published outcome. `None` only if called before the worker
    /// publishes; the write-once contract above means a caller that first
    /// observed [`Self::is_finished`] return `true` always gets `Some` here.
    pub(crate) fn take(&self) -> Option<OffloadOutcome> {
        self.result.lock().take()
    }
}

/// Release an outcome nobody took.
///
/// # Why the release lives here and not on the cancel path
///
/// `axle_coro_cancel` drops the runtime's `Arc` while the pool worker may
/// still hold its own, so **either side can be the last one out** and the two
/// orderings are both ordinary:
///
/// - the worker published, dropped its `Arc`, and the cancel drops the last one;
/// - the cancel removed the entry first, and the worker publishes into a slot
///   only it still references, then drops it.
///
/// `Drop` runs for whichever `Arc` is last, so it closes both; `take()` on the
/// `await` path empties the slot first, so this is never a double free.
/// `ResultDrop::None` is a no-op and every primitive is null-safe, so an
/// unpublished slot costs nothing.
impl Drop for OffloadSlot {
    fn drop(&mut self) {
        // `get_mut` rather than `lock`: `&mut self` proves no other reference
        // exists, so there is no one left to contend with.
        if let Some(outcome) = self.result.get_mut().take() {
            // SAFETY: the slot is being destroyed, so this is the only code
            // that will ever observe `result` — `take()` removes the outcome
            // on the consuming path, and a slot reaching `Drop` still holding
            // one is by construction a slot no `await` took.
            unsafe { outcome.result_drop.release(outcome.result) };
        }
    }
}

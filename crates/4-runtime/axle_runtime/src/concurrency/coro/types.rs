//! Core async runtime types shared across the coro sub-modules.
//!
//! - [`CoroTask`] — the live state-machine entry the event loop advances.
//! - [`ResultDrop`] / [`SlotDrop`] — how a result, an element or a frame slot is
//!   released on a teardown path.
//! - [`THREAD_POLL_TICK`] — the idle-park tick when nothing pending can notify
//!   this thread.
//!
//! Two names the coroutine engine reads are defined below it and re-exported
//! here: [`StashedException`], the captured raise a machine hands its awaiter
//! (owned by [`crate::exception`]), and [`RESUMING`] / [`PARK_DEP`], the cells
//! a task switch trades (owned by [`crate::resume_cells`]). The stackful task
//! layer names both without naming this module.

use core::time::Duration;

use axle_common::abi;

use crate::inbox::Waiting;

pub(crate) use crate::exception::StashedException;
pub(crate) use crate::result_drop::ResultDrop;
pub(crate) use crate::resume_cells::{PARK_DEP, RESUMING};

/// How the frame teardown releases one descriptor-named slot: a value, an owned
/// array, or the join collector a join frame holds.
///
/// The one decoder of the frame descriptor's kind word. Separate from
/// [`ResultDrop`] because a collector box and an array are a frame slot's
/// content, never a coroutine result or a join element.
#[derive(Clone, Copy)]
pub(crate) enum SlotDrop {
    /// The slot holds an owned value.
    Value(ResultDrop),
    /// The slot holds an owned dynamic `T[]`. The release is the function codegen
    /// emitted for the array's shape and named in the entry's destructor word:
    /// it walks the elements the array owns and frees a buffer whose header and
    /// allocator tier the runtime cannot see. `None` — an entry that names no
    /// function — leaks the array rather than guess at its layout.
    Array(Option<extern "C" fn(*mut u8)>),
    /// The slot holds a join's `Async::all` collector box, dropped with
    /// everything it owns. Reached only when a cancel tore the join down before
    /// a terminal step; a terminal step reclaims the box through
    /// `axle_join_finish` and nulls the slot.
    JoinCollector,
}

impl SlotDrop {
    /// The release a descriptor entry's kind word and destructor name.
    pub(crate) fn from_abi(kind: i64, dtor: Option<extern "C" fn(*mut u8)>) -> Self {
        match kind {
            abi::ASYNC_DROP_JOIN_STATE => Self::JoinCollector,
            abi::ASYNC_DROP_ARRAY => Self::Array(dtor),
            abi::ASYNC_DROP_NONE
            | abi::ASYNC_DROP_STRING
            | abi::ASYNC_DROP_SHARED
            | abi::ASYNC_DROP_OWNED => Self::Value(ResultDrop::from_abi(kind, dtor)),
            unrecognised => Self::Value(ResultDrop::from_abi(unrecognised, dtor)),
        }
    }

    /// Release the slot's content (the raw `i64` it holds) exactly once.
    ///
    /// # Safety
    /// As [`ResultDrop::release`]; for an array, `slot` is null or the data
    /// pointer of the array the entry's function was emitted for; for a
    /// collector, `slot` is null or the box `axle_join_begin` minted for this
    /// frame.
    pub(crate) unsafe fn release(self, slot: i64) {
        match self {
            // SAFETY: the caller's contract, passed through unchanged.
            Self::Value(value) => unsafe { value.release(slot) },
            Self::Array(release) => {
                let array = slot as *mut u8;
                // A cleared slot holds nothing; the function is called only on
                // an array the body still owned.
                if let (Some(release), false) = (release, array.is_null()) {
                    release(array);
                }
            }
            // SAFETY: the caller's contract: null, or the live collector box
            // minted for this frame, whose only release this is.
            Self::JoinCollector => unsafe { super::join::drop_join_state(slot as *mut u8) },
        }
    }
}

/// Idle-park tick while an OS thread is the only thing pending — the loop has
/// no readiness event to subscribe to for one and polls it instead. Anything
/// that can notify this thread outright (an offload's completion, a kick onto
/// this carrier's inbox) stretches the park to
/// `crate::coro_scheduler::idle_park::MAX_PARK` instead.
pub const THREAD_POLL_TICK: Duration = Duration::from_micros(200);

/// One live coroutine: the state-machine resume function and the heap frame
/// it advances through.
pub(crate) struct CoroTask {
    /// `i64 (*mut u8)` state-machine function emitted by codegen.
    pub(crate) resume: extern "C" fn(*mut u8) -> i64,
    /// Heap frame (word 0 = `__state`). Owned by the task table.
    pub(crate) frame: *mut u8,
    /// Byte size of the frame, for the paired free.
    pub(crate) frame_size: i64,
    /// Codegen descriptor (rodata): one `{ offset, kind, dtor }` entry per
    /// owned frame field, walked by
    /// [`crate::spawn_args::teardown_coro_frame`] on completion/exception/cancel.
    pub(crate) frame_drops: *const u8,
    pub(crate) frame_drop_count: i64,
    /// How this coroutine's *result* (the `i64` its resume fn returns on
    /// completion) must be released — see [`ResultDrop`]. Stamped by
    /// codegen from the async fn's logical return type. Carried into the
    /// `Done` entry so `axle_coro_cancel` can release the result value; a
    /// normal `await` consumes it instead. Distinct from `frame_drops`,
    /// which covers the *frame's* owned fields, not the result.
    pub(crate) result_drop: ResultDrop,
    /// Re-entrancy guard: a machine being resumed must not be resumed again.
    pub(crate) running: bool,
    /// A cancel arrived while `running` held — the frame was out with the
    /// resume loop, so the cancel could not take it. The round honours the
    /// request when it settles the machine, or before it resumes one the batch
    /// had not reached.
    pub(crate) cancel_requested: bool,
    /// A wake that reached the row while the machine ran.
    pub(crate) owed_wake: OwedWake,
    /// Whether the machine may be registered on a primitive's wait list.
    pub(crate) listing: Listing,
}

/// A wake kept on a coroutine's row because it reached the row while the
/// machine ran.
///
/// The runnable queue is drained with every running machine skipped, and a
/// round nested in a resume (an inline await driving the carrier) drains it
/// while a machine of the outer batch is still out, so a wake pushed there for
/// a running machine can be thrown away before the outer settle. The settle
/// honours the one kept here: the machine is made runnable whatever its resume
/// answered, and looks again.
pub(crate) enum OwedWake {
    None,
    WhileRunning,
}

/// Whether a coroutine may be registered on a primitive's wait list.
///
/// Set when the round files a yield its resume parked on a list, and cleared
/// only when a later resume yields or finishes without that park — the resume
/// that found the primitive ready took the entry off. A wake pops the entry
/// without telling the row, so `Listed` means *may be* registered, which is
/// the side a cancel must err on: a machine torn down with its entry on the
/// list leaves a release to spend its one wake on nobody.
pub(crate) enum Listing {
    Unlisted,
    /// Counted on the thread's inbox meanwhile, so the idle park waits there
    /// for the release's wake rather than on a tick.
    Listed {
        /// Held for its drop, which uncounts the wait.
        _counted: Waiting,
    },
}

// SAFETY: the task table hands each `CoroTask` to exactly one consumer —
// the thread that resumes it — and never aliases the raw frame / resume
// pointers across threads; they stay valid for the frame's lifetime, which
// the table owns.
unsafe impl Send for CoroTask {}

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
use std::os::raw;

use axle_common::abi;

use crate::task::tcb::ResultRelease;
use crate::{marshal, refcount};

pub(crate) use crate::exception::StashedException;
pub(crate) use crate::resume_cells::{PARK_DEP, RESUMING};

/// How to release a *value* sema stamped a kind for, on a teardown path no
/// in-body release reaches: a resolved `Future<T>` result `axle_coro_cancel`
/// discards unawaited, an owned coroutine frame field still live at teardown,
/// or a join's collected element result it will never hand on. The kind is
/// sema's (`axle_hir::AsyncDropKind`, read by codegen and passed as its
/// `axle_common::abi` discriminant); the runtime never re-derives it.
///
/// A join frame's collector box is not a value of any `T` and has its own
/// variant in [`SlotDrop`], so a result or element kind can never be decoded
/// as one.
///
/// The `Shared`/`Owned` variants carry the class destructor codegen resolved
/// (`None` when the class has none).
#[derive(Clone, Copy)]
pub(crate) enum ResultDrop {
    /// A plain value (a scalar `i64`), or a shape this classification does
    /// not cover — an array or another composite `Future<T>` result: nothing
    /// to release. Leak-safe, never a double-free.
    None,
    /// `result` is an owned `AxleString` pointer (`Future<string>`).
    String,
    /// `result` is a `Shared<T>` strong pointer (`Future<Shared<T>>`).
    Shared(Option<extern "C" fn(*mut u8)>),
    /// `result` is a single owned heap object pointer (`Future<T>` for a
    /// plain class `T`).
    Owned(Option<extern "C" fn(*mut u8)>),
}

impl ResultDrop {
    /// The value release a discriminant names, with the class destructor codegen
    /// resolved beside it.
    ///
    /// Read wherever a kind describes a value: a coroutine's result, a join's
    /// element, and — through [`SlotDrop::from_abi`] — a frame slot.
    ///
    /// The array and collector kinds describe a frame slot, never a value, so a
    /// value decodes them as [`Self::None`]. A discriminant outside the ABI also
    /// releases nothing: a runtime paired with a newer codegen leaks, where
    /// dispatching on a number it cannot interpret could free a value that is
    /// not owned. Codegen writes only the `axle_common::abi` discriminants, so
    /// no valid program reaches that arm.
    pub(crate) fn from_abi(kind: i64, dtor: Option<extern "C" fn(*mut u8)>) -> Self {
        match kind {
            abi::ASYNC_DROP_STRING => Self::String,
            abi::ASYNC_DROP_SHARED => Self::Shared(dtor),
            abi::ASYNC_DROP_OWNED => Self::Owned(dtor),
            abi::ASYNC_DROP_NONE | abi::ASYNC_DROP_JOIN_STATE | abi::ASYNC_DROP_ARRAY => Self::None,
            _unrecognised => Self::None,
        }
    }

    /// The release a spawned task's block carries — the same ABI pair, decoded
    /// by the same rule as a coroutine's result.
    pub(crate) fn of_task(release: ResultRelease) -> Self {
        Self::from_abi(release.kind, release.dtor)
    }

    /// Release `result` (the raw `i64` the resume function returned)
    /// exactly once, dispatching on the classification codegen stamped at
    /// creation. Every branch is null-safe, so a result still holding its
    /// zero-init sentinel (the machine threw before its `return`) is a no-op.
    ///
    /// # Safety
    /// `result` must be the exact value a completed resume function
    /// returned for this entry, and this must be the *only* call that will
    /// ever observe it: the caller removes the `Done` entry from the task
    /// table under the borrow before calling this, so a second `await` or
    /// a second `cancel` can never race it (each consumption verb takes the
    /// entry at most once — see `TaskTable::remove`).
    pub(crate) unsafe fn release(self, result: i64) {
        match self {
            ResultDrop::None => {}
            ResultDrop::String => {
                // SAFETY: `result` is the owned `AxleString` pointer a
                // `Future<string>` resume fn returned; `axle_string_free` is
                // null-safe and header-aware.
                unsafe {
                    marshal::axle_string_free(result as *const raw::c_char);
                }
            }
            ResultDrop::Shared(dtor) => {
                let ptr = result as *mut u8;
                // `axle_refcount_decrement` null-checks internally and
                // returns `1` only on the strong count's last drop.
                if refcount::axle_refcount_decrement(ptr) == 1 {
                    // `dtor` is the class's `__dtor(self)` codegen resolved at
                    // create time — a safe `extern "C" fn(*mut u8)`, needing no
                    // `unsafe`; `ptr` is non-null here, owning a live payload.
                    if let Some(dtor) = dtor {
                        dtor(ptr);
                    }
                    refcount::axle_shared_free(ptr);
                }
            }
            ResultDrop::Owned(dtor) => {
                let ptr = result as *mut u8;
                if !ptr.is_null() {
                    // Same contract as the `Shared` arm: `dtor` is the
                    // resolved class destructor, a safe fn-pointer call.
                    if let Some(dtor) = dtor {
                        dtor(ptr);
                    }
                    // SAFETY: `ptr` is the raw `malloc` allocation a
                    // `HeapOwned<T>`-returning resume fn produced (no
                    // `[capacity|length]` header, unlike an array), freed
                    // exactly once under the same contract as this whole
                    // method (see the `# Safety` section above).
                    unsafe { libc::free(ptr as *mut libc::c_void) };
                }
            }
        }
    }
}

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
    /// Dependency this machine is parked on (the handle its last re-entry
    /// guard found not done). `None` = runnable.
    pub(crate) blocked_on: Option<i64>,
}

// SAFETY: the task table hands each `CoroTask` to exactly one consumer —
// the thread that resumes it — and never aliases the raw frame / resume
// pointers across threads; they stay valid for the frame's lifetime, which
// the table owns.
unsafe impl Send for CoroTask {}

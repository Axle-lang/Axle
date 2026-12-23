//! A raise captured off one execution context's slot, carried to the context
//! that consumes it.
//!
//! Every hand-over of a raise across a context boundary rides this value: a
//! machine's completion to its awaiter, a task's end to its carrier, a worker
//! thread's end to its joiner, a borrowed task's result to its owner. It lives
//! with the slot it is captured from and re-stashed onto, so the layers that
//! carry it — the task control block, the coroutine engine, a carrier's inbox —
//! name the exception runtime and not one another.
//!
//! Entry: built by the capture (`crate::coro_scheduler::capture_pending`), which
//! leaves the throwing slot empty. Exit: consumed exactly once, by
//! [`StashedException::restash`] or [`StashedException::discard`].

use super::native_throw::NativeCapture;
use super::{__axle_throw, free_exception, restash_native};

/// A captured in-flight exception, carried from the throwing context to the one
/// that consumes it.
pub(crate) struct StashedException {
    /// The thrown object pointer. Re-thrown verbatim **only** when
    /// `native_capture` is `None` (a user heap exception, independently
    /// owned). For a native throw it aliases the per-thread placeholder and
    /// must not be re-thrown directly — `native_capture` carries the data.
    pub(crate) ptr: *mut u8,
    /// The registered class id the raise was thrown under.
    pub(crate) class_id: u32,
    /// `Some(capture)` when the exception was native-thrown — see
    /// [`NativeCapture`] for why it is a copy. `None` for a user heap exception
    /// (re-thrown via `ptr`).
    pub(crate) native_capture: Option<NativeCapture>,
}

impl StashedException {
    /// Re-raise the capture on the calling thread's live slot — the consuming
    /// side of an `await` or a join. A native throw is rebuilt from its owned
    /// capture; a heap exception object is re-thrown as-is.
    ///
    /// # Safety
    ///
    /// Must run on the thread that next polls `axle_has_exception` — the
    /// consumer, whose post-call poll routes the raise to its `catch`.
    pub(crate) unsafe fn restash(self) {
        // SAFETY: the caller's contract; `ptr` is only thrown on the heap path,
        // where the object outlives the capture.
        unsafe {
            match &self.native_capture {
                Some(capture) => restash_native(capture, self.class_id),
                None => __axle_throw(self.ptr, self.class_id),
            }
        }
    }

    /// Release a **discarded** capture — one that will never be re-stashed or
    /// handed to a catch binding (an `Future::all` non-first child, a cancelled
    /// resolved-with-exception future). This is the single final owner, so it
    /// frees the thrown object exactly once.
    ///
    /// A user heap exception (`native_capture == None`) owns its `ptr`
    /// independently and is freed. A native throw's `ptr` aliases the
    /// per-thread placeholder (never heap) and owns only its `native_capture`
    /// copy, which drops with `self` — nothing to free.
    ///
    /// # Safety
    ///
    /// `self` must be genuinely abandoned: not re-stashed ([`Self::restash`])
    /// and not delivered to a catch. Calling this on a capture that is also
    /// re-stashed would free a pointer the live exception slot still owns.
    pub(crate) unsafe fn discard(self) {
        if self.native_capture.is_none() {
            // SAFETY: a heap exception object, independently owned; freed once
            // here as the abandoned capture's sole owner. `free_exception` is
            // additionally null- and placeholder-guarded.
            unsafe { free_exception(self.ptr) };
        }
    }
}

// SAFETY: a `StashedException` is moved (never copied) from the throwing
// context to its single consumer, so no two threads hold it at once.
// `native_capture` owns its copies; `ptr` is dereferenced only on the heap path.
unsafe impl Send for StashedException {}

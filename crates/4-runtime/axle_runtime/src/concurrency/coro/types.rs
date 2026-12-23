//! Core scheduler types shared across the coro sub-modules.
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

use core::ptr;
use core::time::Duration;

use axle_common::abi;

use crate::coro::holder::Holder;
use crate::handle_bind::RunOrigin;
use crate::inbox::Waiting;
use crate::refusal::{self, Door, LaunchReclaim, Refusal};
use crate::spawn_args;

pub(crate) use crate::exception::StashedException;
pub(crate) use crate::result_drop::ResultDrop;
pub(crate) use crate::resume_cells::{PARK_DEP, RESUMING};

/// How the frame teardown releases one descriptor-named slot: a value, an owned
/// array, or the join collector a join frame holds.
///
/// Decodes the frame descriptor's kind word for a release
/// ([`spawn_args::names_a_join_collector`] only peeks at it). Separate from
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
    /// The slot holds a join's `Future::all` collector box, dropped with
    /// everything it owns. Reached only when a cancel drops a waiting join before
    /// a terminal step; a terminal step reclaims the box through
    /// `axle_join_finish` and nulls the slot.
    JoinCollector,
}

impl SlotDrop {
    /// The release a descriptor entry's kind word and destructor name.
    pub(crate) fn from_abi(kind: i64, dtor: Option<extern "C" fn(*mut u8)>) -> Self {
        match kind {
            abi::SLOT_DROP_JOIN_STATE => Self::JoinCollector,
            abi::SLOT_DROP_ARRAY => Self::Array(dtor),
            abi::SLOT_DROP_NONE
            | abi::SLOT_DROP_STRING
            | abi::SLOT_DROP_SHARED
            | abi::SLOT_DROP_OWNED => Self::Value(ResultDrop::from_abi(kind, dtor)),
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

/// The narrowest frame a resume can read: its `__state` word.
pub(crate) const STATE_WORD_BYTES: i64 = size_of::<i64>() as i64;

/// A coroutine's state machine and the heap frame it advances through: what a
/// resume needs, and what a teardown gives back.
///
/// `Copy`, because the row keeps one while the round resumes the machine from
/// another; whoever takes the row out of play is the one that tears it down.
#[derive(Clone, Copy)]
pub(crate) struct CoroFrame {
    /// `i64 (*mut u8)` state-machine emitted by codegen.
    pub(crate) resume: extern "C" fn(*mut u8) -> i64,
    /// The heap block, whose word 0 is the `__state` field.
    pub(crate) base: *mut u8,
    /// Byte size of the block, for the paired free.
    pub(crate) size: i64,
    /// Codegen descriptor (rodata): one `{ offset, kind, dtor }` entry per
    /// owned slot of the block.
    pub(crate) drops: *const u8,
    pub(crate) drop_count: i64,
    /// What a `spawn` handed the machine beside its frame.
    pub(crate) handed: HandedArguments,
}

/// The arguments a `spawn` gave away to a machine: the block the launch packed
/// them in, and the launch's own function that unpacks it and releases each.
///
/// The machine reads its arguments from its frame, which only borrows them;
/// what the launch transferred or counted for it is released once it is over,
/// as a stackful task's entry does after its target returns.
#[derive(Clone, Copy)]
pub(crate) struct HandedArguments {
    pub(crate) block: *mut u8,
    pub(crate) reclaim: LaunchReclaim,
}

impl HandedArguments {
    /// Nothing handed: a call, whose caller keeps what it lent, or a launch
    /// whose arguments owe nothing.
    pub(crate) const NONE: Self = Self {
        block: ptr::null_mut(),
        reclaim: LaunchReclaim::NONE,
    };
}

impl CoroFrame {
    /// Whether the block holds the state word every resume reads first.
    fn holds_its_state(&self) -> bool {
        !self.base.is_null() && self.size >= STATE_WORD_BYTES
    }

    /// The frame, or `None` after releasing one no resume could read and raising
    /// at `door`.
    ///
    /// # Safety
    ///
    /// As [`Self::teardown`], and nothing has resumed the frame.
    pub(crate) unsafe fn accepted_at(self, door: Door) -> Option<Self> {
        if self.holds_its_state() {
            return Some(self);
        }
        // SAFETY: the caller's contract; a null block releases nothing, and a
        // short one no slot that lies outside it.
        unsafe { self.teardown() };
        refusal::raise(door, Refusal::FrameTooSmall);
        None
    }

    /// Release every slot the block still owns, then the block, then what the
    /// launch handed the machine — last, because a slot may borrow from it.
    ///
    /// # Safety
    ///
    /// The frame came from `axle_spawn_args_alloc`, no resume is running on it,
    /// and this is its one teardown.
    pub(crate) unsafe fn teardown(self) {
        // SAFETY: the caller's contract; the descriptor is the one codegen laid
        // out for this frame.
        unsafe {
            spawn_args::teardown_coro_frame(self.base, self.size, self.drops, self.drop_count)
        };
        self.handed.reclaim.release(self.handed.block);
    }
}

/// Who asked for a coroutine to run, and so who answers for its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoroOrigin {
    /// A call: the caller ran the first segment and holds the handle. What the
    /// machine takes, it takes as `caller`, whose wait it is part of.
    Called { caller: Holder },
    /// A `spawn`: it runs to its end like any task, whatever its awaiter does,
    /// and its outcome is owed to the thread that holds the handle's row.
    Spawned(RunOrigin),
}

impl CoroOrigin {
    /// Whether the coroutine is a task of its own, counted on the load of the
    /// carrier that runs it.
    pub(crate) fn is_spawned(self) -> bool {
        match self {
            CoroOrigin::Spawned(_) => true,
            CoroOrigin::Called { .. } => false,
        }
    }

    /// The holder a called coroutine acts for; a spawned one acts for itself.
    pub(crate) fn caller(self) -> Option<Holder> {
        match self {
            CoroOrigin::Called { caller } => Some(caller),
            CoroOrigin::Spawned(_) => None,
        }
    }
}

/// One live coroutine: its machine and frame, and what its row records between
/// two resumes.
pub(crate) struct CoroTask {
    /// The machine and its frame. Owned by the task table.
    pub(crate) frame: CoroFrame,
    /// Whether a call or a `spawn` made it.
    pub(crate) origin: CoroOrigin,
    /// How this coroutine's *result* (the `i64` its resume fn returns on
    /// completion) must be released — see [`ResultDrop`]. Stamped by
    /// codegen from the function's logical return type. Carried into the
    /// outcome so a result nobody awaits is released; an `await` consumes it
    /// instead. The frame's own owned fields are
    /// [`Self::frame`]'s to release.
    pub(crate) result_drop: ResultDrop,
    /// Re-entrancy guard: a machine being resumed must not be resumed again.
    pub(crate) running: bool,
    /// A wake that reached the row while the machine ran.
    pub(crate) owed_wake: OwedWake,
    /// Whether the machine may be registered on a primitive's wait list.
    pub(crate) listing: Listing,
}

impl CoroTask {
    /// Whether this is a `Future::all` waiting for a child. It runs no code of
    /// the program, so a cancel drops it with the values it collected instead of
    /// keeping them until its slowest child ends.
    pub(crate) fn is_waiting_join(&self) -> bool {
        // SAFETY: the descriptor and its count are the ones the frame was
        // created with.
        let is_join =
            unsafe { spawn_args::names_a_join_collector(self.frame.drops, self.frame.drop_count) };
        is_join && !self.running
    }

    /// The row of a coroutine nothing has resumed yet.
    pub(crate) fn unstarted(frame: CoroFrame, origin: CoroOrigin, result_drop: ResultDrop) -> Self {
        Self {
            frame,
            origin,
            result_drop,
            running: false,
            owed_wake: OwedWake::None,
            listing: Listing::Unlisted,
        }
    }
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
/// without telling the row, so `Listed` means *may be* registered: the idle
/// park then waits for one wake too many, never one too few.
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

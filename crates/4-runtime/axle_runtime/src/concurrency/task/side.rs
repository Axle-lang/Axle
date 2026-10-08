//! The task side of the switch: the code that runs on a task's own stack and
//! hands control back to the carrier that brought it in.
//!
//! # Pipeline role
//!
//! A task is entered at [`resume_into_task`] — the entry every task's stack
//! begins at — and leaves that stack only through [`park_on`], the suspension
//! a consuming wait on a handle takes when its caller is the task itself,
//! through [`park_until`], the same wait bounded by a deadline, through
//! [`park_waiting`], the one a wait on a primitive that holds its own waiters
//! takes, or from the end of its body. Every route does the same three things,
//! and [`suspend`] is where: record the verdict the carrier reads back after the
//! switch, park this context's arena, exception state and scheduler state and
//! bring the carrier frame's back, and switch. The verdict's reader, the other
//! side of the switch, and the loop that resumes a parked task are
//! [`crate::carrier`].
//!
//! No wait on a task's stack drives a loop of its own. A loop there would run
//! the other tasks of the carrier above this one, and a wait cannot return
//! before every frame above it has: the earliest deadline would wait for the
//! latest, and a task waiting on the one below it would wait forever.
//!
//! # Entry / exit invariants
//!
//! Entry: a frame running on a task's stack, with this thread's carrier frame
//! recorded — a null one is control handed to nothing, which both routes refuse
//! with a diagnostic. Exit: never by returning. Each route ends in a switch, and
//! the only way back in is the carrier resuming the task, which re-enters a
//! `loop` rather than a saved frame.
//!
//! The arena travels as an opaque slot on the context control is handed to, and
//! [`crate::arena::slot`] owns that slot's layout and the argument for it. What
//! is owed here is the ordering: the live arena is parked *before* the switch,
//! so the frame that resumes finishes accumulating into the arena it left.
//!
//! The handshake both sides of the switch read — [`SWITCHER`], the frame to
//! hand control back to, and [`YIELD`], the verdict a task leaves — is declared
//! here, on the side that cannot name the other: the carrier writes and reads
//! it, and this module names nothing of the carrier.

use core::cell::Cell;

use crate::arena::{self, ArenaSlot};
use crate::coro::axle_coro_is_done;
use crate::coro::consume::consume_or_raise;
use crate::coro_scheduler::capture_pending;
use crate::diag;
use crate::halt;
use crate::os_time::Monotonic;
use crate::stack::switch::axle_task_switch;
use crate::task::tcb::{current_task, current_task_handle, TaskContext, TaskControlBlock};
use crate::thread::file_into_tasks;

/// Why the task that switched out did so — the verdict the carrier acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Yield {
    /// Nothing has been recorded yet: what the carrier writes before it
    /// switches a task in, so that reading it back means the task left its
    /// stack without saying why — which no path does.
    Unrecorded,
    /// Suspended, waiting on the handle it names.
    Parked { on: i64 },
    /// Suspended on a primitive that holds the waiter itself and wakes it by
    /// handle — see [`park_waiting`].
    Waiting,
    /// Returned the value it names.
    Finished { result: i64 },
}

thread_local! {
    /// The context of the carrier frame that switched the running task in.
    ///
    /// A task cannot find it any other way: a switch restores registers and
    /// nothing else, so "where do I hand control back" is not on the stack the
    /// task runs on. The carrier writes it before every switch and puts the
    /// previous value back after, so a loop entered from inside a coroutine
    /// resume on the carrier frame hands the outer step's context back
    /// untouched when it returns.
    pub(crate) static SWITCHER: Cell<*mut TaskContext> = const { Cell::new(core::ptr::null_mut()) };

    /// Why the task that just switched out did so. Written by the task's two
    /// outbound paths and read by the carrier immediately after the switch
    /// returns, so it needs no save and restore around a nested loop: nothing
    /// runs between the verdict and its reader.
    pub(crate) static YIELD: Cell<Yield> = const { Cell::new(Yield::Unrecorded) };
}

/// Park the running task's arena on its own context, and bring the carrier
/// frame's back in.
///
/// Called immediately before the switch that hands control back, because the
/// arena is a property of whoever runs: left in place, the frame that resumes
/// would accumulate into the arena the task still holds, and the next rewind on
/// either side would reclaim objects the other is using.
///
/// # Safety
///
/// `leaving` must address the live `TaskContext` of the task this thread is
/// running, and `to` the live carrier frame it was switched in from. Both
/// belong to this thread and neither is borrowed across the switch.
unsafe fn hand_arena_back(leaving: *mut TaskContext, to: *mut TaskContext) {
    // SAFETY: the caller guarantees `to` is a live carrier frame, and the switch
    // sites are the only writers of a frame's `ctx_extra`.
    let entering: *mut ArenaSlot = unsafe { (*to).ctx_extra.cast() };
    if entering.is_null() {
        // Every frame that switches a task in puts its own slot there first, so
        // a null means control is returning to a context nothing ever switched a
        // task from.
        diag::abort_with_diag(format_args!(
            "a task hands its arena back to a carrier frame that holds none"
        ));
    }
    // SAFETY: as above — the running task's own context word, which nothing
    // else writes while the task runs. `slot_of` finds the slot
    // `crate::carrier::switch_in` minted on it.
    let parked = unsafe { arena::slot_of(core::ptr::addr_of_mut!((*leaving).ctx_extra)) };
    arena::switch_arena(parked, entering);
}

/// Wait for `handle` from inside a task, consuming it: park, and
/// let the carrier resume this frame when the dependency settles.
///
/// The re-check is on the way back in, not only at the entry: a wake is a
/// permission to look, never a transfer, and a task woken by a dependency that
/// vanished finds its handle still unsettled and parks again.
pub(crate) fn park_on(handle: i64) -> i64 {
    loop {
        if let Some(value) = consume_or_raise(handle) {
            return value;
        }
        suspend(Yield::Parked { on: handle });
    }
}

/// Wait from inside a task until `handle` is ready to consume or `deadline`
/// passes, whichever is first: `true` when the handle is ready.
///
/// The task parks on the handle and the deadline at once, and the carrier frame
/// below drives both (see the module header). Nothing is consumed: the caller
/// does that, or gives the handle up.
pub(crate) fn park_until(handle: i64, deadline: Monotonic) -> bool {
    loop {
        // SAFETY: a read-only peek; any `i64` is acceptable input.
        if unsafe { axle_coro_is_done(handle) } {
            return true;
        }
        if Monotonic::now() >= deadline {
            return false;
        }
        // Registered before the switch: nothing of this thread runs between
        // the registration and the carrier filing this block back, so the
        // deadline cannot pass with the block missing from the table.
        if let Some(me) = current_task_handle() {
            file_into_tasks(|t| t.wake_at(deadline, me));
        }
        suspend(Yield::Parked { on: handle });
    }
}

/// Suspend the running task on a dependency the task table holds no row for.
///
/// The caller has already registered this task with the primitive that will
/// wake it by handle, so the carrier files the block back with no queue entry.
/// Registering before the switch closes the lost-wake window: nothing of this
/// thread runs before the carrier files the block.
pub(crate) fn park_waiting() {
    suspend(Yield::Waiting);
}

/// Suspend the running task and let its carrier act on `verdict`: record why the
/// task is leaving, park this context's arena on the one control is handed to,
/// and switch.
///
/// The binding and the carrier frame are read on **each** call: the carrier
/// rebuilds the block's `Box` on every park, invalidating any pointer kept from
/// before.
fn suspend(verdict: Yield) {
    let to = SWITCHER.with(Cell::get);
    let Some(task) = current_task() else {
        diag::abort_with_diag(format_args!(
            "a task suspended on a thread that no longer binds it"
        ));
    };
    if to.is_null() {
        diag::abort_with_diag(format_args!(
            "task suspended with no carrier to hand back to"
        ));
    }
    YIELD.with(|slot| slot.set(verdict));
    // SAFETY: `task` is this thread's binding, so it is a live block this thread
    // is running and no `&mut` to it is held — the carrier gave the raw
    // capability away for exactly this window. `to` is the carrier frame
    // suspended in the switch that brought this task in, so it is live and it is
    // what this call returns into.
    unsafe { hand_state_back(task, to) };
    // SAFETY: as above.
    unsafe { axle_task_switch(core::ptr::addr_of_mut!((*task).context), to) };
}

/// Hand the carrier frame its arena and its context state back, parking the
/// task's own beside its context.
///
/// # Safety
///
/// `task` must be this thread's running block and `to` the live carrier frame
/// it was switched in from, as [`hand_arena_back`] states; the block's `parked`
/// field holds the carrier's state for exactly as long as the task runs, and
/// nothing else reaches it.
unsafe fn hand_state_back(task: *mut TaskControlBlock, to: *mut TaskContext) {
    // SAFETY: the caller's contract.
    unsafe {
        hand_arena_back(core::ptr::addr_of_mut!((*task).context), to);
        (*core::ptr::addr_of_mut!((*task).parked)).trade();
    }
}

/// The entry every task's stack begins at: run the body the block carries,
/// record its result, and hand the carrier back its context.
///
/// [`Stack::prepare_resume`](crate::stack::block::Stack::prepare_resume) lays a
/// frame that calls this, so it is reached the way a C function is — one
/// argument in a register, on a 16-byte aligned stack — and it never returns: a
/// task that returned would land on the resume trampoline's `ud2`, because there
/// is nothing above it to return to.
pub(crate) extern "C" fn resume_into_task(arg: *mut u8) {
    let task: *mut TaskControlBlock = arg.cast();
    // SAFETY: `prepare` laid this frame with the block's own address, the block
    // is alive for as long as the task runs — the carrier holds the only
    // capability to it — and `TaskBody` is `Copy`, so the pair comes out by
    // value and no reference to the block is created.
    let body = unsafe { (*task).body };
    let result = (body.entry)(body.arg);
    // Captured before the hand-back exchanges this exception state away.
    let outcome = capture_pending();
    // SAFETY: as above; the field is written through the raw capability and no
    // reference to the block is created.
    unsafe { core::ptr::addr_of_mut!((*task).outcome).write(outcome) };
    YIELD.with(|slot| slot.set(Yield::Finished { result }));
    let to = SWITCHER.with(Cell::get);
    if to.is_null() {
        diag::abort_with_diag(format_args!(
            "task finished with no carrier to hand back to"
        ));
    }
    // SAFETY: as above; `to` is the carrier frame suspended in the switch that
    // brought this task in, and it is live because it is what this call returns
    // into.
    unsafe { hand_state_back(task, to) };
    // SAFETY: as above.
    unsafe { axle_task_switch(core::ptr::addr_of_mut!((*task).context), to) };
    // Reached only by a switch back into a task that already recorded its
    // result: the loop that owned this task took the verdict and dropped its
    // block, so there is no state here to resume.
    halt::abort()
}

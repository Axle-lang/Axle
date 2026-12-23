//! One step of a carrier's loop, and the switch into the task it runs.
//!
//! [`run_step`] is the loop's body wherever the loop is — a carrier the
//! registry created, `main` driving an await, an OS thread's body waiting on a
//! primitive — and [`run_one_task`] is its task half: take a block, switch it
//! in, act on the verdict it leaves behind. Every one of those runs on a
//! thread's own stack: a wait on a task's stack parks the task instead of
//! driving ([`super::drive::wait_consumed`]).
//!
//! The handshake the switch carries — the frame to hand control back to and
//! the verdict a task leaves — is the task side's ([`crate::task_side`]): the
//! carrier writes and reads it, and the task side names nothing of the carrier.

use core::cell::Cell;

use crate::arena;
use crate::diag;
use crate::handle_bind::{self, HandleOwner, RunOrigin};
use crate::injector::{SendFrame, SendTask};
use crate::stack::switch::axle_task_switch;
use crate::task::tcb::{
    bind_current, clear_current, current_task_handle, TaskContext, TaskControlBlock,
};
use crate::task_side::{Yield, SWITCHER, YIELD};
use crate::thread::{file_into_tasks, with_tasks};

use super::drain;

/// One step of this thread's loop: apply the wakes a peer carried here, settle
/// what has been posted to this carrier — a handoff's outcome, a task it lent
/// whose result came home — then a round of the coroutine scheduler, then one
/// stackful task. `true` when any of them made progress.
///
/// Wakes come first: each makes runnable a task a peer is blocked on. The
/// inbox drains run only when something was posted
/// ([`crate::inbox::take_posted`]), since an idle step is the common case and
/// each drain takes the inbox's lock. Every phase runs every step, so a busy
/// coroutine round cannot starve the task queue, nor a task that never parks
/// the drain that makes its dependency runnable.
///
/// The task half runs under the task's own `RESUMING` / `PARK_DEP`, traded at
/// the switch ([`switch_in`]), so a drive from inside a resume cannot park the
/// enclosing machine on a handle it never awaited.
pub(crate) fn run_step() -> bool {
    let posted = crate::inbox::take_posted();
    let wakes = posted && drain::wake_round();
    let handoff = posted && drain::settle_round();
    let loans = posted && crate::loan::settle_round();
    crate::coro_scheduler::look_at_reactor_on_budget();
    let coro = crate::coro_round::run_one_round();
    let task = run_one_task();
    wakes || handoff || loans || coro || task
}

/// What this carrier runs next.
enum NextTask {
    /// A task with a stack to switch into, and whose table holds its row.
    Block(Box<TaskControlBlock>, RunOrigin),
    /// A spawned coroutine that has never run, and whose table holds its row.
    /// One that has is the coroutine round's to resume.
    Frame(SendFrame, RunOrigin),
}

impl NextTask {
    /// The task that left the injector, run for the thread `origin` names.
    fn injected(work: SendTask, origin: RunOrigin) -> Self {
        match work {
            SendTask::Block(block) => NextTask::Block(block.into_block(), origin),
            SendTask::Frame(frame) => NextTask::Frame(frame, origin),
        }
    }
}

/// The next task this carrier is to run.
///
/// Its own tasks first, and only then the injector: a task a peer lent this
/// carrier belongs to the same loop and the same step budget as its own work.
/// The injector hands a carrier nothing it owns — see [`crate::injector::take`]
/// — until a peer has had [`crate::injector::RECLAIM_AFTER`] to take it; past
/// that, the owner takes its own task back and runs it itself.
///
/// A carrier a publish claimed and that runs a task of its own first is not on
/// its way to the queue any more, so the claim is spent and its wake passed on
/// before the task runs ([`crate::injector::pass_on_claim`]).
fn next_task() -> Option<NextTask> {
    if let Some(block) = with_tasks(|t| t.take_stackful()).flatten() {
        crate::injector::pass_on_claim();
        let handle = block.identity().handle();
        let origin = loan_origin(handle).unwrap_or(RunOrigin::Owned);
        return Some(NextTask::Block(block, origin));
    }
    if let Some(task) = crate::injector::take() {
        return Some(NextTask::injected(
            task.work,
            RunOrigin::Borrowed(task.owner),
        ));
    }
    // A task of this carrier's own that no peer took in time: it runs here, on
    // the table that holds its row, and the loan it was counted as is over.
    let reclaimed = crate::injector::reclaim()?;
    crate::inbox::with_existing_inbox(|inbox| inbox.note_returned());
    Some(NextTask::injected(reclaimed, RunOrigin::Owned))
}

/// `Borrowed` when this carrier is running `handle` on another thread's
/// behalf, `None` when the row is its own.
///
/// A borrowed task requeued after a park looks, from this table, exactly like
/// an owned one. A carrier's loan is told apart by the handle's owner tag; a
/// loan from a thread outside the pool carries no tag, and is told apart by the
/// home it was lent with ([`crate::loan::is_lent_by_a_thread`]). Read wrong, a
/// borrowed task's result lands on the borrower's table while its owner waits
/// on a row that never comes.
fn loan_origin(handle: i64) -> Option<RunOrigin> {
    match handle_bind::owner_of(handle)? {
        HandleOwner::Carrier(owner) => (crate::carrier_registry::peek_carrier() != Some(owner))
            .then_some(RunOrigin::Borrowed(HandleOwner::Carrier(owner))),
        HandleOwner::Unbound => crate::loan::is_lent_by_a_thread(handle)
            .then_some(RunOrigin::Borrowed(HandleOwner::Unbound)),
    }
}

/// Run the next task, if there is one. `true` when the loop advanced.
///
/// A coroutine runs its first segment here, on this thread's own stack, and the
/// round resumes it from then on.
pub(crate) fn run_one_task() -> bool {
    refuse_a_task_stack();
    match next_task() {
        None => false,
        Some(NextTask::Block(block, origin)) => run_block(block, origin),
        Some(NextTask::Frame(frame, origin)) => {
            let handle = frame.handle();
            file_into_tasks(|t| t.insert_coro(handle, frame.into_row(origin)));
            crate::coro_round::start_one(handle);
            true
        }
    }
}

/// Switch into `block` and file it by what it did. `true`: the loop advanced.
///
/// A task leaves a verdict — parked on what the table can name, parked on a
/// primitive that holds it, or finished — and [`crate::settle`] files it by
/// origin. Leaving none means a switch out no path here performed, and aborts.
fn run_block(block: Box<TaskControlBlock>, origin: RunOrigin) -> bool {
    let handle = block.identity().handle();
    // A raw capability, not a reborrow: the carrier writes the context after
    // the task has taken a `&mut` over the whole table.
    let this: *mut TaskControlBlock = Box::into_raw(block);
    let verdict = switch_in(this);
    // A binding left on the task that just left would name a block the settle
    // below may free, and the next fault on this stack would read it.
    if !clear_current() {
        diag::abort_with_diag(format_args!(
            "this thread can no longer clear the binding it ran task {handle} under"
        ));
    }
    // Each handler reconstructs the block exactly once, and each carries the
    // `this` capability and the safety argument that goes with it.
    match verdict {
        Yield::Parked { on } => crate::settle::parked(handle, this, on),
        Yield::Waiting => crate::settle::waiting(handle, this),
        Yield::Finished { result } => crate::settle::finished(origin, handle, this, result),
        Yield::Unrecorded => diag::abort_with_diag(format_args!(
            "task {handle} left its stack without recording why"
        )),
    }
}

/// Stop the process if this step runs on a task's stack.
///
/// The carrier binds one task at a time, from the thread's own frame
/// ([`bind_current`]): every wait reached on a task's stack parks the task
/// instead of driving ([`super::drive::wait_consumed`]). A step entered there
/// would switch a second task in over the first, and the fault path, which knows
/// one bound task, would misjudge every fault on the stack left below — so it is
/// refused loudly rather than run.
fn refuse_a_task_stack() {
    if let Some(handle) = current_task_handle() {
        diag::abort_with_diag(format_args!(
            "a carrier step was driven from the stack of task {handle}"
        ));
    }
}

/// Switch into `this` and return the verdict the task left behind.
///
/// The binding is set **last** on the way in and cleared by the caller on the
/// way out. Last, because the binding is what the fault path reads to decide
/// whose stack a fault belongs to, and everything before the switch still runs
/// on this frame's stack — minting the task's arena slot allocates. The switch's
/// own save half, which runs after the binding, pushes onto this thread's
/// stack, which no resolver grows — see [`bind_current`].
fn switch_in(this: *mut TaskControlBlock) -> Yield {
    // Per call, not per carrier: this frame is re-entered only through its own
    // restore, so the saved side need not outlive the call.
    let mut mine = TaskContext::empty();
    // The way back carries this frame's arena, so every trip back restores it.
    let leaving = arena::current_or_mint();
    mine.ctx_extra = leaving.cast();
    // SAFETY: `this` is the unique capability to a live block, and its context
    // is not running, so its `ctx_extra` is a word nothing else writes.
    let entering = unsafe { arena::slot_of(core::ptr::addr_of_mut!((*this).context.ctx_extra)) };
    let from: *mut TaskContext = core::ptr::addr_of_mut!(mine);
    let previous = SWITCHER.with(|slot| slot.replace(from));
    YIELD.with(|slot| slot.set(Yield::Unrecorded));
    arena::switch_arena(leaving, entering);
    // SAFETY: the caller holds `this` as the unique capability to a live block;
    // the field holds the task's parked state and, for as long as the task
    // runs, this frame's — nothing else reaches it.
    unsafe { (*core::ptr::addr_of_mut!((*this).parked)).trade() };
    // SAFETY: the caller holds `this` as the unique capability to a live block,
    // which is the contract `bind_current` states.
    if !unsafe { bind_current(this) } {
        diag::abort_with_diag(format_args!(
            "this thread can no longer bind the task it is about to run"
        ));
    }
    // SAFETY: `from` is this frame's own context, live across the whole switch;
    // `this` is the unique capability to the block, whose head is the context
    // the switch addresses — the layout `TaskControlBlock` exists to guarantee.
    // Neither pointer is derived from a borrow the incoming task can invalidate:
    // the block is out of the table, and `from` belongs to this frame.
    unsafe { axle_task_switch(from, core::ptr::addr_of_mut!((*this).context)) };
    SWITCHER.with(|slot| slot.set(previous));
    YIELD.with(Cell::get)
}

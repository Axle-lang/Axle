//! The task control block — everything the runtime knows about one task that is
//! not on its stack.
//!
//! Its first member is the [`TaskContext`] the switch saves and restores, and
//! that placement is the ABI: [`axle_task_switch`](crate::stack::switch::axle_task_switch)
//! is handed a pointer to the head, so a `*mut TaskControlBlock` is a valid
//! `*mut TaskContext` and no caller offsets into the block to find it. Past the
//! head sit what the carrier and the fault path need: the task's [`Stack`], the
//! exception state and the coroutine scheduler state parked with it, and the
//! identity the abort message names.
//!
//! A block owns the task's arena slot too, though the slot's address rides in
//! the context word (`ctx_extra`) rather than in a field: the carrier mints it on
//! the task's first switch in, and the block dropping is what releases it —
//! whether the task finished or the thread ended with it still parked.
//!
//! The extent of the task's stack — base, limit and reservation — is in the
//! head, since the switch must store the outgoing extent (see
//! [`crate::stack::switch`]); [`TaskControlBlock::into_stack`] reads back the
//! limit the platform moved while the task grew.
//!
//! # Preparing a task nobody has run yet
//!
//! [`TaskControlBlock::prepare`] is the one function that makes a fresh task
//! switchable: [`Stack::prepare_resume`] lays its first frame before the first
//! switch, with the [`ResumeEntry`] the spawner hands in and the block's own
//! address as its argument, so what the task is to run is reachable from the
//! stack it runs on. The entry is handed in rather than named here: the task
//! side reads this block, and naming it back would make the two modules one.
//!
//! The stack is handed in rather than reserved here. Who owns a mapping is the
//! carrier's question — it may have a recycled one of the right shape idle — and
//! a block has no interest in the answer. What this module does own is the
//! layout the block must have: the context first, so the switch can be handed
//! the block as a context.
//!
//! # The current task
//!
//! A thread running a task binds it here, so the fault path can name the task
//! whose stack overflowed without walking a registry — which it could not do in
//! signal context anyway. The binding is a plain thread-local cell: the running
//! task is the one this thread is inside, and nothing but this thread writes it.
//!
//! A thread binds one task at a time, from its own frame: every loop that
//! switches a task in runs on a thread's stack, because a wait on a task's
//! stack parks the task rather than driving, and the task half of
//! [`crate::carrier::run_step`] refuses to run on one. So the only stack the
//! binding can fail to name is the thread's own, around the switch — see
//! [`bind_current`].

use core::cell::Cell;

use axle_common::abi;

use super::context_state::ContextState;
use crate::arena;
use crate::exception::StashedException;
use crate::stack::block::Stack;
#[cfg(target_family = "windows")]
use crate::stack::switch::ActivationContextStack;

/// The switch's register-save record, defined beside the assembly that reads
/// it and re-exported here because a block's head is one.
pub use crate::stack::switch::TaskContext;

/// Which task something is, in the terms a diagnostic can print.
///
/// `name` is `&'static str` rather than owned text because the only reader that
/// matters is the fault path, which runs in signal context: it may not allocate,
/// so it may not name a task by a string it would have to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TaskIdentity {
    /// What the task is called in the abort message.
    name: &'static str,
    /// The handle the task was spawned under, so two tasks of the same shape are
    /// still told apart in the report.
    handle: i64,
}

impl TaskIdentity {
    /// The identity of the task spawned under `handle`.
    pub(crate) const fn new(name: &'static str, handle: i64) -> TaskIdentity {
        TaskIdentity { name, handle }
    }

    /// What the task is called in a diagnostic.
    pub(crate) const fn name(&self) -> &'static str {
        self.name
    }

    /// The handle the task was spawned under.
    pub(crate) const fn handle(&self) -> i64 {
        self.handle
    }
}

/// The function a fresh task's resume frame calls, with the block's own address
/// as its one argument — the first code that runs on the task's stack.
pub(crate) type ResumeEntry = extern "C" fn(*mut u8);

/// What a task is to run, and with what: the codegen-emitted entry and the
/// argument block the spawn built.
///
/// Stored on the block because the switch carries no argument; the frame's
/// entry reads it back off the block it was handed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TaskBody {
    /// The program's entry for this task, returning the task's widened result.
    pub(crate) entry: extern "C" fn(*mut u8) -> i64,
    /// The argument block the entry takes: the spawn's copied arguments, owned
    /// by whoever built them until the task reads them.
    pub(crate) arg: *mut u8,
}

/// How the result a task returns is released when nobody consumes it — the
/// `ASYNC_DROP_*` discriminant and class destructor the spawn site passed, kept
/// as the ABI pair rather than decoded.
///
/// Raw because the block names nothing of the coroutine engine that owns the
/// decoding; the settle that files the outcome decodes it, once.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ResultRelease {
    /// The `axle_common::abi::ASYNC_DROP_*` discriminant.
    pub(crate) kind: i64,
    /// The class destructor for the kinds that call one, `None` otherwise.
    pub(crate) dtor: Option<extern "C" fn(*mut u8)>,
}

impl ResultRelease {
    /// A result with nothing to release: a scalar, or a spawn site that named
    /// no release — leaked rather than freed when unconsumed.
    pub(crate) const NONE: ResultRelease = ResultRelease {
        kind: abi::ASYNC_DROP_NONE,
        dtor: None,
    };
}

/// One task's stack, its parked exception state and its identity, behind the
/// context the switch reads.
#[repr(C)]
pub(crate) struct TaskControlBlock {
    /// The switch's view of this task. Must stay first.
    pub(crate) context: TaskContext,
    /// What the task runs once it is switched into.
    pub(crate) body: TaskBody,
    /// How the task's result is released if its handle is abandoned or dropped
    /// unawaited — carried here because the row it is filed into is written
    /// only when the task finishes, possibly on another carrier.
    result_release: ResultRelease,
    /// The exception, profiler and scheduler state of whichever side of the
    /// switch is *not* running: the task's own while it is parked, the carrier
    /// frame's while the task runs. Both sides trade it with the thread's cells
    /// around each switch, so a task is entered under its own state and never
    /// the enclosing frame's.
    pub(crate) parked: ContextState,
    /// The raise a finished task left in flight, captured on the task's own
    /// side of the switch — where its exception state still is — for the
    /// carrier to file with the result.
    pub(crate) outcome: Option<StashedException>,
    identity: TaskIdentity,
    stack: Stack,
    /// The activation-context stack the switch points the TEB at while this
    /// task runs; the context's `activation_stack` word holds its address.
    ///
    /// Its cache list links point at the stack itself, so it is attached only
    /// once the box has fixed the block's address. Every task a switch enters
    /// therefore carries a real pointer, which keeps `ACTIVATION_STACK_UNSET`
    /// confined to contexts that have never been saved: a context switched to
    /// after being switched from holds the word it left under.
    #[cfg(target_family = "windows")]
    activation: ActivationContextStack,
}

impl TaskControlBlock {
    /// Build a task that has never run, ready for its first switch, on `stack`.
    ///
    /// The block is boxed **before** the resume frame is laid, since the frame's
    /// argument is the block's own, stable address. `resume` is the entry the
    /// frame calls (`resume_into_task`), and `body` what it finds there.
    ///
    /// `None` when the stack cannot hold a resume frame; `stack` is dropped, so
    /// the mapping is released.
    pub(crate) fn prepare(
        identity: TaskIdentity,
        stack: Stack,
        body: TaskBody,
        resume: ResumeEntry,
    ) -> Option<Box<TaskControlBlock>> {
        let extent = stack.platform_extent();
        let mut block = Box::new(TaskControlBlock {
            context: TaskContext {
                stack_base: extent.base,
                stack_limit: extent.limit,
                stack_reservation: extent.reservation,
                ..TaskContext::empty()
            },
            body,
            result_release: ResultRelease::NONE,
            parked: ContextState::empty(),
            outcome: None,
            identity,
            stack,
            #[cfg(target_family = "windows")]
            activation: ActivationContextStack::empty(),
        });
        // Attached on the box's final address; see the `activation` field.
        #[cfg(target_family = "windows")]
        {
            block.context.activation_stack = block.activation.attach();
        }
        let this: *mut TaskControlBlock = core::ptr::addr_of_mut!(*block);
        // SAFETY: `block` is this function's own `Box`, alive for the whole
        // call, so `this` is a unique capability over a stable allocation. Both
        // accesses go through the raw pointer: no reference to the block is
        // created, so the borrow `prepare_resume` takes over one field cannot
        // overlap a borrow of the block.
        let sp = unsafe { (*this).stack.prepare_resume(resume, this.cast()) }?;
        block.context.sp = sp;
        Some(block)
    }

    /// Give the stack back — to the carrier's pool, which recycles the mapping
    /// for the next task of its shape instead of paying a map/unmap pair.
    ///
    /// The payload is taken apart by hand rather than dropped, so the stack can
    /// be read out by value: the arena slot is released, the parked state and an
    /// uncollected outcome dropped in place — everything the destructor would
    /// have done — and the cell freed. The receiver is the `Box`, whose cell the
    /// `MaybeUninit` drop below returns.
    pub(crate) fn into_stack(self: Box<Self>) -> Stack {
        let this = Box::into_raw(self);
        // SAFETY: `this` is the block `self` owned and nothing else aliases it;
        // the borrow ends with this block, before the cell is freed below.
        let stack = unsafe {
            let block: &mut TaskControlBlock = &mut *this;
            block.release_arena();
            // The block owns its activation-context stack, and the field's
            // destructor does not run below. A task that activated a context
            // and returned never reached a deactivation, so the loader's frames
            // are released here, on the path that still holds the block.
            #[cfg(target_family = "windows")]
            block.activation.release();
            // The last switch out of the task saved the platform's view of how
            // far the stack grew; the pool's reset needs it on the platform
            // that grows stacks behind the runtime's back.
            let limit = block.context.stack_limit;
            block.stack.observe_platform_limit(limit);
            core::ptr::drop_in_place(core::ptr::addr_of_mut!(block.parked));
            // An outcome still here was never filed, so this is its last owner
            // and nothing will re-stash it.
            if let Some(stashed) = block.outcome.take() {
                stashed.discard();
            }
            // The stack is read out below and the activation stack released
            // above; every field left behind is trivial, so no destructor runs
            // over the bitwise copy.
            core::ptr::read(core::ptr::addr_of!(block.stack))
        };
        // SAFETY: `MaybeUninit<TaskControlBlock>` has the block's own size and
        // alignment and carries no drop glue, so this returns exactly the cell
        // `TaskControlBlock::prepare`'s `Box::new` took, without running the
        // `Stack` destructor over the bits read out above.
        unsafe {
            drop(Box::from_raw(
                this.cast::<core::mem::MaybeUninit<TaskControlBlock>>(),
            ));
        }
        stack
    }

    /// Hand the arena slot this task carries back to the runtime.
    ///
    /// The slot belongs to the **block**, not the thread, so it is released when
    /// the block becomes unreachable — through [`Self::into_stack`], or when the
    /// task table drops a parked block at thread end. A second release is a
    /// no-op: `release_slot` clears the field first.
    fn release_arena(&mut self) {
        // SAFETY: `self` is a whole block and this is the only capability to it;
        // its context has stopped running, so the slot parked on `ctx_extra` is
        // the task's own and nothing will switch into it again.
        unsafe { arena::release_slot(core::ptr::addr_of_mut!(self.context.ctx_extra)) };
    }

    /// What the task is called, and the handle it was spawned under.
    pub(crate) fn identity(&self) -> TaskIdentity {
        self.identity
    }

    /// Stamp how this task's result is released. Written by the spawn alone,
    /// before the block is filed or published.
    pub(crate) fn set_result_release(&mut self, release: ResultRelease) {
        self.result_release = release;
    }

    /// How this task's result is released when nobody consumes it.
    pub(crate) fn result_release(&self) -> ResultRelease {
        self.result_release
    }

    /// The task's stack.
    #[cfg(test)]
    pub(crate) fn stack(&self) -> &Stack {
        &self.stack
    }
}

impl Drop for TaskControlBlock {
    /// A block that becomes unreachable hands its arena slot back, whichever
    /// path dropped it — see [`TaskControlBlock::release_arena`].
    fn drop(&mut self) {
        self.release_arena();
        if let Some(stashed) = self.outcome.take() {
            // SAFETY: the block is the capture's single owner and nothing will
            // re-stash it — the block that would have filed it is going away.
            unsafe { stashed.discard() };
        }
    }
}

// A `TaskControlBlock` handed to the switch is handed as a `TaskContext`, and
// that is only sound while the context is the block's first member.
const _: () = assert!(core::mem::offset_of!(TaskControlBlock, context) == 0);

thread_local! {
    /// The task this thread is currently running, or null outside one. A plain
    /// cell rather than a registry: the running task is this thread's own, so
    /// there is nothing to synchronise against.
    static CURRENT: Cell<*mut TaskControlBlock> = const { Cell::new(core::ptr::null_mut()) };
}

/// Record `task` as the one this thread is running. `false` when the thread's
/// storage is gone, which only a thread being torn down reaches.
///
/// Bound *before* the switch in and cleared *after* the switch back, so around
/// each switch the thread runs on the carrier's stack while the binding names
/// the task. A fault there is foreign to the task's reservation and declined —
/// right, since a thread's own stack is the platform's to report.
///
/// # Safety
///
/// `task` must point to a live block this thread is about to run, through a
/// capability that may write it — the carrier's own `Box`, never a reborrow of
/// a shared reference: the fault path takes `&mut` over the block's stack from
/// this pointer while the suspended switch holds a shared borrow of its
/// context. The block stays live until the binding is cleared.
pub(crate) unsafe fn bind_current(task: *mut TaskControlBlock) -> bool {
    CURRENT.try_with(|slot| slot.set(task)).is_ok()
}

/// Forget the current task. `false` when the thread's storage is gone.
pub(crate) fn clear_current() -> bool {
    CURRENT
        .try_with(|slot| slot.set(core::ptr::null_mut()))
        .is_ok()
}

/// The task this thread is running, if any.
pub(crate) fn current_task() -> Option<*mut TaskControlBlock> {
    let task = CURRENT.try_with(Cell::get).ok()?;
    if task.is_null() {
        None
    } else {
        Some(task)
    }
}

/// The handle the running task was spawned under, or `None` outside a task —
/// the identity a primitive records a parked task by.
pub(crate) fn current_task_handle() -> Option<i64> {
    let task = current_task()?;
    // SAFETY: the binding is the block this thread is running, so it is live and
    // this thread is inside it — no `&mut` to the block is held while it
    // executes, the carrier having given the raw capability away for exactly
    // that window.
    Some(unsafe { (*task).identity().handle() })
}

/// The two fields the fault path reaches, apart: the identity by value and the
/// stack through a `&mut` over that one field.
///
/// Never through a reference to the block. A driver suspended in the switch that
/// brought this task in holds a shared borrow of the block's *context*, and a
/// `&mut` over the whole block would overlap it — a borrow reaching into one
/// field does not reach the other.
///
/// # Safety
///
/// `task` must be the block this thread is bound to — [`current_task`] — so it
/// is live and reachable from this thread alone, and the returned borrow must
/// end before it is switched out.
pub(crate) unsafe fn fault_view<'a>(task: *mut TaskControlBlock) -> (TaskIdentity, &'a mut Stack) {
    // SAFETY: the caller states that `task` is this thread's bound block; the
    // read is a copy and the borrow covers the stack alone.
    unsafe { ((*task).identity, &mut (*task).stack) }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};

    use crate::stack::block::StackLayout;
    #[cfg(target_family = "windows")]
    use crate::stack::switch::ACTIVATION_STACK_UNSET;
    use crate::stack::switch::{axle_task_switch, RESUME_ALIGNMENT};

    use super::*;

    /// The default-shaped stack every block test runs on — the platform's
    /// mapping is [`crate::stack::block`]'s subject, not this module's.
    fn default_stack() -> Stack {
        Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack")
    }

    /// An entry that does nothing — for the tests that exercise preparation and
    /// the fault path rather than the round trip.
    extern "C" fn noop(_arg: *mut u8) -> i64 {
        0
    }

    /// A body around `noop`, for the tests that never switch into the task.
    fn noop_body() -> TaskBody {
        TaskBody {
            entry: noop,
            arg: core::ptr::null_mut(),
        }
    }

    /// The resume entry a carrier hands every block it prepares.
    const RESUME: ResumeEntry = crate::task_side::resume_into_task;

    /// The round trip the whole substrate exists for: switch into a task that
    /// has never run, let it switch back, and confirm the caller resumed after
    /// the call — then switch in again and confirm the task resumed where it
    /// left off rather than restarting.
    #[test]
    fn test_switch_round_trip_resumes_both_contexts_where_they_left_off() {
        static ROUNDS: AtomicUsize = AtomicUsize::new(0);
        static RESUMED: AtomicBool = AtomicBool::new(false);
        static CHILD: AtomicPtr<TaskContext> = AtomicPtr::new(core::ptr::null_mut());
        static MAIN: AtomicPtr<TaskContext> = AtomicPtr::new(core::ptr::null_mut());

        extern "C" fn body(_arg: *mut u8) {
            let from = CHILD.load(Ordering::SeqCst);
            let to = MAIN.load(Ordering::SeqCst);
            ROUNDS.fetch_add(1, Ordering::SeqCst);
            // SAFETY: both names were published below from live storage — the
            // task block, and the test frame this thread is suspended inside.
            unsafe { axle_task_switch(from, to) };
            // Reached only by the second switch in: a task resumed where it left
            // off, rather than starting over, is the whole of what a context
            // switch must preserve.
            ROUNDS.fetch_add(1, Ordering::SeqCst);
            RESUMED.store(true, Ordering::SeqCst);
            // SAFETY: as above.
            unsafe { axle_task_switch(from, to) };
        }

        ROUNDS.store(0, Ordering::SeqCst);
        RESUMED.store(false, Ordering::SeqCst);

        // A bare context rather than `prepare`, whose entry hands back to a
        // carrier: this test holds the switch pair alone.
        let stack = default_stack();
        let extent = stack.platform_extent();
        let mut child = TaskContext {
            sp: stack
                .prepare_resume(body, core::ptr::null_mut())
                .expect("the stack holds a resume frame"),
            stack_base: extent.base,
            stack_limit: extent.limit,
            stack_reservation: extent.reservation,
            ..TaskContext::empty()
        };
        let mut main = TaskContext::empty();
        CHILD.store(&mut child as *mut TaskContext, Ordering::SeqCst);
        MAIN.store(&mut main as *mut TaskContext, Ordering::SeqCst);

        // SAFETY: `main` is this frame's live context and `child` the one laid
        // above, whose stack `stack` keeps mapped for the whole test.
        unsafe { axle_task_switch(&mut main, &child) };
        assert_eq!(ROUNDS.load(Ordering::SeqCst), 1, "the body ran once");
        // SAFETY: as above; the child's context now holds the point inside the
        // body where it switched out.
        unsafe { axle_task_switch(&mut main, &child) };
        assert_eq!(
            ROUNDS.load(Ordering::SeqCst),
            2,
            "a resumed task must continue, not restart"
        );
        assert!(RESUMED.load(Ordering::SeqCst));
    }

    /// The switch is handed the context from the block's head, so the frame
    /// `prepare` laid must lie inside the task's own stack — and be aligned for
    /// the entry the trampoline calls.
    #[test]
    fn test_prepare_puts_the_resume_pointer_inside_the_tasks_own_stack() {
        extern "C" fn body(_arg: *mut u8) -> i64 {
            0
        }
        let task = TaskControlBlock::prepare(
            TaskIdentity::new("prepared", 2),
            default_stack(),
            TaskBody {
                entry: body,
                arg: core::ptr::null_mut(),
            },
            RESUME,
        )
        .expect("the platform prepares a task");
        let sp = task.context.sp;
        assert!(task.stack().contains(sp), "sp must be in the task's stack");
        assert!(
            sp >= task.stack().base() + task.stack().page(),
            "above the guard"
        );
        assert_eq!(
            sp % RESUME_ALIGNMENT,
            0,
            "the entry is called on an aligned boundary"
        );
    }

    /// The extent `prepare` seeds the context with is the one the stack
    /// describes to the platform — what the switch writes into the thread's
    /// stack bounds before the task's first instruction.
    #[test]
    fn test_prepare_seeds_the_context_with_the_stacks_platform_extent() {
        let task = TaskControlBlock::prepare(
            TaskIdentity::new("bounded", 5),
            default_stack(),
            noop_body(),
            RESUME,
        )
        .expect("the platform prepares a task");
        let extent = task.stack().platform_extent();
        assert_eq!(task.context.stack_base, extent.base, "the high end");
        assert_eq!(task.context.stack_limit, extent.limit, "the low end");
        assert_eq!(
            task.context.stack_reservation, extent.reservation,
            "the reservation the platform grows down to"
        );
        assert_eq!(extent.base, task.stack().limit());
        assert_eq!(extent.reservation, task.stack().base());
        assert!(
            extent.limit > extent.reservation && extent.limit <= extent.base,
            "the low end lies inside the reservation"
        );
    }

    /// The switch hands the thread the block's own activation-context stack, so
    /// the context must name the one the block owns and not the unset marker.
    #[cfg(target_family = "windows")]
    #[test]
    fn test_prepare_puts_the_blocks_own_activation_stack_on_the_context() {
        let task = TaskControlBlock::prepare(
            TaskIdentity::new("activated", 4),
            default_stack(),
            noop_body(),
            RESUME,
        )
        .expect("the platform prepares a task");
        assert_eq!(
            task.context.activation_stack,
            core::ptr::addr_of!(task.activation) as usize,
            "the context does not name the block's own activation-context stack"
        );
        assert_ne!(task.context.activation_stack, ACTIVATION_STACK_UNSET);
    }

    /// Binding is what tells the fault path whose stack it is looking at.
    #[test]
    fn test_bind_and_clear_report_the_current_task() {
        assert!(current_task().is_none(), "a test thread starts unbound");
        let mut task = TaskControlBlock::prepare(
            TaskIdentity::new("bound", 3),
            default_stack(),
            noop_body(),
            RESUME,
        )
        .expect("the platform prepares a task");
        let ptr = &mut *task as *mut TaskControlBlock;
        // SAFETY: `task` is the test's own `Box`, so `ptr` is a unique
        // capability over it and nothing else borrows the block.
        assert!(unsafe { bind_current(ptr) });
        assert_eq!(current_task(), Some(ptr));
        assert!(clear_current());
        assert!(current_task().is_none());
    }

    /// The identity a timeout would report is the one the block was built with.
    #[test]
    fn test_identity_reports_the_name_and_handle_it_was_built_with() {
        let id = TaskIdentity::new("carrier-3", 17);
        assert_eq!(id.name(), "carrier-3");
        assert_eq!(id.handle(), 17);
    }
}

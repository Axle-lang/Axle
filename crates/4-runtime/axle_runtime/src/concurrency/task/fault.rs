//! What a fault on a task's stack means for the task: grow its stack, stop the
//! process naming it, or hand the fault on.
//!
//! [`resolve_task_fault`] is the resolver [`crate::stack::grow`]'s handler asks,
//! and it answers from the binding [`crate::task::tcb::bind_current`] keeps —
//! the task this thread is inside. It runs in signal context on unix and on the
//! overflowing stack on Windows, so it takes no lock, allocates nothing and
//! reads nothing but that one block.

use crate::stack::block::Stack;
use crate::stack::grow::{
    abort_exhausted, abort_refused, FaultClass, FaultDisposition, FaultReport, GrowOutcome,
};
use crate::task::tcb::{current_task, fault_view, TaskControlBlock, TaskIdentity};

/// Arm the fault path for this thread and register [`resolve_task_fault`] as the
/// process-wide resolver.
///
/// Per thread, because the room a handler runs in must not be the stack that
/// just overflowed; the resolver registration is process-wide and happens on
/// the first call alone. `false` when the platform refuses either, in which
/// case a spent stack cannot be reported as one.
pub(crate) fn arm_task_faults() -> bool {
    crate::stack::grow::set_fault_resolver(resolve_task_fault)
        && crate::stack::grow::arm_fault_stack()
}

/// Answer a fault by growing the running task's stack, or by naming it and
/// stopping when the reservation is spent.
///
/// The [`FaultResolver`](crate::stack::grow::FaultResolver) [`arm_task_faults`]
/// registers; it touches only the bound task, through [`fault_view`] alone. A
/// fault outside that task's reservation — the carrier's own stack, in the
/// window around a switch — is answered `Unhandled`, so it reaches the debugger
/// or the default action instead of an infinite resume.
pub(crate) fn resolve_task_fault(report: FaultReport) -> FaultDisposition {
    let addr = match report {
        FaultReport::Address(addr) => addr,
        // Dispatched on the overflowing stack: the bound task is the one spent
        // only if its reservation holds this handler's own frame.
        FaultReport::StackOverflow => {
            let Some(task) = bound_task_whose_stack_holds(handler_frame_address()) else {
                return FaultDisposition::Unhandled;
            };
            // SAFETY: `task` is this thread's bound block, and the borrow ends in
            // the abort below.
            let (identity, stack) = unsafe { fault_view(task) };
            spent(identity, stack)
        }
    };
    let Some(task) = bound_task_whose_stack_holds(addr) else {
        return FaultDisposition::Unhandled;
    };
    // SAFETY: `task` is this thread's bound block, and the borrow ends before
    // this handler returns — long before it is switched out.
    let (identity, stack) = unsafe { fault_view(task) };
    match stack.classify_fault(addr) {
        FaultClass::Grows => match stack.grow_toward(addr) {
            GrowOutcome::Grew { .. } => FaultDisposition::Resume,
            GrowOutcome::Exhausted { .. } => spent(identity, stack),
            GrowOutcome::Refused { fault, .. } => refused(identity, stack, fault),
            // Contradicts `Grows`; declining lets a debugger see the real address
            // rather than a cause invented here.
            GrowOutcome::AlreadyCommitted => FaultDisposition::Unhandled,
        },
        FaultClass::Exhausted => spent(identity, stack),
        // A real memory error, or another stack's: resuming would fault forever.
        FaultClass::Committed | FaultClass::Foreign => FaultDisposition::Unhandled,
    }
}

/// The bound block, when its reservation holds `addr`.
fn bound_task_whose_stack_holds(addr: usize) -> Option<*mut TaskControlBlock> {
    current_task().filter(|&task| {
        // SAFETY: `task` is this thread's bound block, and the borrow ends with
        // this closure.
        let (_, stack) = unsafe { fault_view(task) };
        stack.contains(addr)
    })
}

/// An address inside the frame this handler runs on, which on Windows is the
/// stack that overflowed.
///
/// `black_box` keeps the local in memory: an address the optimiser can see
/// unused is one it may never materialise.
fn handler_frame_address() -> usize {
    let marker = 0u8;
    core::hint::black_box(core::ptr::addr_of!(marker)) as usize
}

/// The one outcome that stops the process because the reservation ran out, named
/// so the match above reads as the question it is. The handle goes in the
/// report beside the name: every spawned task shares the name, and the handle is
/// what tells which of them it was.
fn spent(identity: TaskIdentity, stack: &Stack) -> ! {
    abort_exhausted(
        identity.name(),
        identity.handle(),
        stack.base(),
        stack.reserved(),
    )
}

/// The other outcome that stops the process: memory the task was entitled to,
/// which the platform would not hand over. Apart from [`spent`] because the two
/// send a reader to opposite fixes — a bigger reservation, or a mapping that works.
fn refused(identity: TaskIdentity, stack: &Stack, fault: usize) -> ! {
    abort_refused(
        identity.name(),
        identity.handle(),
        stack.base(),
        stack.reserved(),
        fault,
    )
}

#[cfg(test)]
mod tests {
    use crate::stack::block::{Stack, StackLayout};
    use crate::task::tcb::{bind_current, clear_current, TaskBody, TaskControlBlock, TaskIdentity};

    use super::*;

    extern "C" fn noop(_arg: *mut u8) -> i64 {
        0
    }

    fn prepared(name: &'static str, handle: i64) -> Box<TaskControlBlock> {
        TaskControlBlock::prepare(
            TaskIdentity::new(name, handle),
            Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack"),
            TaskBody {
                entry: noop,
                arg: core::ptr::null_mut(),
            },
            crate::task_side::resume_into_task,
        )
        .expect("the platform prepares a task")
    }

    /// A fault on the running task's uncommitted page is growth, and the growth
    /// lands on that task's stack — not on some other stack the resolver might
    /// have picked.
    #[test]
    fn test_resolve_task_fault_grows_the_current_tasks_stack() {
        let mut task = prepared("grower", 4);
        let ptr = &mut *task as *mut TaskControlBlock;
        let before = task.stack().committed();
        let fault = task.stack().top() - 1;
        // SAFETY: as above — `task` is the test's own `Box` and the borrow of
        // its stack ended with `before`.
        assert!(unsafe { bind_current(ptr) });
        assert_eq!(
            resolve_task_fault(FaultReport::Address(fault)),
            FaultDisposition::Resume
        );
        assert!(
            task.stack().committed() > before,
            "the running task's stack is the one that grows"
        );
        clear_current();
    }

    /// With no task bound there is nothing to grow, and answering `Unhandled` is
    /// what stops the handler from resuming a fault it cannot fix.
    #[test]
    fn test_resolve_task_fault_without_a_current_task_is_unhandled() {
        assert!(current_task().is_none());
        assert_eq!(
            resolve_task_fault(FaultReport::Address(0x1000)),
            FaultDisposition::Unhandled
        );
        assert_eq!(
            resolve_task_fault(FaultReport::StackOverflow),
            FaultDisposition::Unhandled,
            "an overflow with no task bound is the thread's own stack, not ours"
        );
    }

    /// A fault on some other task's stack is not the running task's to grow,
    /// even when that stack is one of this thread's: a task bound from the
    /// thread's own frame names exactly one reservation, and committing into
    /// another would hand memory to a task that is not running.
    #[test]
    fn test_resolve_task_fault_on_another_tasks_stack_is_unhandled() {
        let mut running = prepared("running", 6);
        let other = prepared("other", 7);
        let before = other.stack().committed();
        let ptr = &mut *running as *mut TaskControlBlock;
        // SAFETY: `running` is this test's own `Box`.
        assert!(unsafe { bind_current(ptr) });
        assert_eq!(
            resolve_task_fault(FaultReport::Address(other.stack().top() - 1)),
            FaultDisposition::Unhandled
        );
        assert_eq!(
            other.stack().committed(),
            before,
            "nothing was committed there"
        );
        clear_current();
    }

    /// A fault inside the running task's committed frames is a real memory
    /// error: resuming it would fault again forever.
    #[test]
    fn test_resolve_task_fault_inside_committed_frames_is_unhandled() {
        let mut task = prepared("committed", 8);
        let ptr = &mut *task as *mut TaskControlBlock;
        let inside = task.stack().limit() - 64;
        // SAFETY: as above.
        assert!(unsafe { bind_current(ptr) });
        assert_eq!(
            resolve_task_fault(FaultReport::Address(inside)),
            FaultDisposition::Unhandled
        );
        clear_current();
    }
}

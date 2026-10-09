//! What a fault on a reserved-but-uncommitted stack page means, and what the
//! handler does about it.
//!
//! [`Stack::classify_fault`] answers which of four things a faulting address is
//! — a page to commit, the terminal guard, a genuine memory error inside
//! committed frames, or nothing of ours — and [`Stack::grow_toward`] commits
//! down to the page the fault landed in. Both are pure decisions over a
//! [`Stack`]'s own bookkeeping, so both are unit-testable without a signal.
//!
//! The handler is the thin part: it hands the platform's [`FaultReport`] to the
//! registered [`FaultResolver`] and does what it answers. That resolver lives
//! with the layer that knows the live tasks — it alone can name whose stack a
//! fault belongs to — and it must take no lock, allocate nothing and touch no
//! state shared with another thread: on unix it runs on an alternate signal
//! stack, on the very thread whose stack has just overflowed. On Windows the
//! memory manager grows a task's stack itself (see [`crate::stack::block`]),
//! so the handler there only ever answers the end of growth.
//! [`abort_exhausted`] and [`abort_refused`] are the diagnostics for the two
//! outcomes that are not a resume: one per way a growth fails, so neither claims
//! what the other means.
//!
//! Entry: [`set_fault_resolver`] arms one process-wide handler and
//! [`arm_fault_stack`] gives the calling thread room for it to run in. Exit:
//! a fault the resolver declines goes on to whatever handled it before this
//! runtime — on unix the action the signal held when the handler was installed,
//! on Windows the next handler in the chain — and from there to the debugger or
//! the process's end, rather than looping on a handler that wants to fix
//! nothing; [`disarm_fault_stack`] gives a thread's room back at its teardown.

use core::fmt;

use crate::diag;
use crate::stack::block::{CommitRefusal, Stack};

/// Which kind of fault a signal's address is, asked of one stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FaultClass {
    /// Inside a committed page: growth cannot help, the frames are live memory.
    Committed,
    /// In the uncommitted gap above the terminal guard — the next page down is
    /// what the fault wanted.
    Grows,
    /// At or below the terminal guard: the reservation is fully spent.
    Exhausted,
    /// Outside this stack's reservation — some other stack, or not a stack.
    Foreign,
}

/// What [`Stack::grow_toward`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GrowOutcome {
    /// Committed `[to, from)`, and the faulting instruction may be re-executed.
    Grew {
        /// The committed boundary before the growth.
        from: usize,
        /// The committed boundary after it.
        to: usize,
    },
    /// The fault was above the committed boundary — growth is not what it needs.
    AlreadyCommitted,
    /// The address is at or below the terminal guard: the reservation is spent.
    Exhausted {
        /// The address that faulted.
        fault: usize,
        /// Total address space the stack had reserved.
        reserved: usize,
    },
    /// Inside the reservation and refused by the platform: the address was one this
    /// stack was entitled to, and the mapping is what failed. Kept apart from
    /// [`GrowOutcome::Exhausted`] because the two send a reader to opposite fixes —
    /// a bigger reservation, or a mapping that works.
    Refused {
        /// The address that faulted.
        fault: usize,
        /// Total address space the stack had reserved.
        reserved: usize,
    },
}

/// What the platform reported: an address that faulted, or — where the
/// platform grows stacks itself and says so when it cannot — that the running
/// stack overflowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FaultReport {
    /// A memory access at this address faulted.
    Address(usize),
    /// The platform's own stack growth reached the end of the running stack's
    /// reservation. Only Windows reports it, so it is unconstructed elsewhere;
    /// no address, since the stack it names is the one running.
    #[cfg_attr(not(windows), allow(dead_code))]
    StackOverflow,
}

/// What the fault handler should do with the fault it was asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FaultDisposition {
    /// The page is committed; re-execute the faulting instruction.
    Resume,
    /// Not ours to fix — hand the fault to whatever handled it before this
    /// runtime, which ends the process unless that handler fixes it.
    Unhandled,
}

/// Resolves a fault report to a disposition. Registered by the layer that
/// owns the task registry; runs in signal context, so it may not lock or
/// allocate.
pub(crate) type FaultResolver = fn(FaultReport) -> FaultDisposition;

impl Stack {
    /// Which kind of fault `addr` is for this stack.
    ///
    /// The order of the tests is the whole answer: containment first, so
    /// neighbour stacks — which share no address — never see each other's
    /// faults, then the committed/uncommitted boundary, then the terminal guard.
    pub(crate) fn classify_fault(&self, addr: usize) -> FaultClass {
        if !self.contains(addr) {
            return FaultClass::Foreign;
        }
        if addr >= self.top() {
            return FaultClass::Committed;
        }
        if addr < self.base() + self.page() {
            return FaultClass::Exhausted;
        }
        FaultClass::Grows
    }

    /// Commit every page between the committed boundary and the one `fault`
    /// lands in, so the faulting instruction finds memory when it re-executes.
    ///
    /// Whole pages down to the *page containing* the fault, not one page: a
    /// frame larger than a page — an array local, a deep prologue — faults
    /// several pages below the boundary at once, and committing one would fault
    /// again immediately.
    pub(crate) fn grow_toward(&mut self, fault: usize) -> GrowOutcome {
        let floor = self.base() + self.page();
        if fault < floor {
            return GrowOutcome::Exhausted {
                fault,
                reserved: self.reserved(),
            };
        }
        let from = self.top();
        if fault >= from {
            return GrowOutcome::AlreadyCommitted;
        }
        let page_mask = self.page() - 1;
        let to = fault & !page_mask;
        let reserved = self.reserved();
        match self.extend_commit_down(from - to) {
            Ok(()) => GrowOutcome::Grew { from, to },
            Err(CommitRefusal::OutOfReservation) => GrowOutcome::Exhausted { fault, reserved },
            Err(CommitRefusal::PlatformRefused) => GrowOutcome::Refused { fault, reserved },
        }
    }
}

/// Report a spent reservation and stop. Never returns.
///
/// The message names the reserve size (which limit to raise) and the task by
/// name and handle (which recursion to bound) — every spawned task shares a
/// name. Written through [`diag::abort_from_fault`], which takes no lock and
/// allocates nothing.
pub(crate) fn abort_exhausted(
    task_name: &str,
    task_handle: i64,
    stack_base: usize,
    reserved: usize,
) -> ! {
    let report = GrowthReport {
        task_name,
        task_handle,
        stack_base,
        reserved,
        failure: GrowthFailure::Exhausted,
    };
    diag::abort_from_fault(format_args!("{report}"))
}

/// Report a mapping that failed inside an intact reservation, and stop. Never
/// returns.
///
/// Apart from [`abort_exhausted`] for the reason [`GrowOutcome::Refused`] is.
pub(crate) fn abort_refused(
    task_name: &str,
    task_handle: i64,
    stack_base: usize,
    reserved: usize,
    fault: usize,
) -> ! {
    let report = GrowthReport {
        task_name,
        task_handle,
        stack_base,
        reserved,
        failure: GrowthFailure::Refused { fault },
    };
    diag::abort_from_fault(format_args!("{report}"))
}

/// Which way a growth failed — the half of [`GrowthReport`] the two aborts
/// differ in.
#[derive(Debug, Clone, Copy)]
enum GrowthFailure {
    /// The fault landed at or below the terminal guard.
    Exhausted,
    /// The platform would not commit the page at `fault`, inside the
    /// reservation.
    Refused { fault: usize },
}

/// The sentence a growth abort writes, apart from the abort so its wording can
/// be read by a test; [`diag::abort_from_fault`] puts the runtime's prefix in
/// front of it. Formatting it allocates nothing: it is written into the fault
/// path's stack buffer.
#[derive(Debug, Clone, Copy)]
struct GrowthReport<'a> {
    task_name: &'a str,
    task_handle: i64,
    stack_base: usize,
    reserved: usize,
    failure: GrowthFailure,
}

impl fmt::Display for GrowthReport<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            task_name,
            task_handle,
            stack_base,
            reserved,
            failure,
        } = *self;
        match failure {
            GrowthFailure::Exhausted => write!(
                out,
                "task '{task_name}' (handle {task_handle}) exhausted its stack — \
                 touched memory below the reserve floor (reserved {reserved} bytes at \
                 {stack_base:#x})"
            ),
            GrowthFailure::Refused { fault } => write!(
                out,
                "task '{task_name}' (handle {task_handle}) could not grow its stack \
                 — the platform refused to commit the page at {fault:#x}, inside a \
                 reservation of {reserved} bytes at {stack_base:#x}; the reservation is \
                 intact and the mapping is what failed"
            ),
        }
    }
}

/// Arm the process-wide fault handler, which will ask `resolver` about each
/// fault. `false` when the platform refuses to install it.
///
/// Installed once however many carriers arm: a second vectored handler on
/// Windows would run the resolver twice per exception.
pub(crate) fn set_fault_resolver(resolver: FaultResolver) -> bool {
    sys::set_fault_resolver(resolver)
}

/// Give the calling thread what the handler needs to run when this thread's
/// stack cannot take another frame: an alternate signal stack on unix, a stack
/// guarantee on Windows.
///
/// Per thread, because the stack a handler must not use is the one that just
/// overflowed. `false` when the platform refuses, in which case a fault on an
/// exhausted task stack cannot be reported at all.
pub(crate) fn arm_fault_stack() -> bool {
    sys::arm_fault_stack()
}

/// Release what [`arm_fault_stack`] gave this thread — called by the thread's
/// teardown, after the last task it carried is gone.
pub(crate) fn disarm_fault_stack() {
    sys::disarm_fault_stack()
}

// ── Platform seam ───────────────────────────────────────────────────────
// The four decisions above are the whole of the growth logic; everything below
// only turns a platform's fault notification into a call to the registered
// resolver. Each target this runtime builds for reaches exactly one file.

#[cfg(unix)]
#[path = "grow_sys_unix.rs"]
mod sys;

#[cfg(windows)]
#[path = "grow_sys_windows.rs"]
mod sys;

// A target with neither fault API reaches this, and the message names the file
// to add rather than leaving a link-time mystery.
#[cfg(not(any(unix, windows)))]
compile_error!(
    "axle_runtime: stack has no fault API for this target \
     — add a `grow_sys_*.rs` beside the unix and windows ones"
);

#[cfg(test)]
mod tests {
    use crate::stack::block::{Stack, StackLayout};

    use super::*;

    fn reserved() -> Stack {
        Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack")
    }

    /// A fault just below the committed boundary is growth, which is what a
    /// push that outran the commit produces.
    #[test]
    fn test_classify_fault_just_below_the_boundary_grows() {
        let stack = reserved();
        assert_eq!(stack.classify_fault(stack.top() - 1), FaultClass::Grows);
    }

    /// A fault inside the committed region is a real memory error: committing
    /// more could not help, and treating it as growth would loop.
    #[test]
    fn test_classify_fault_inside_the_commit_is_not_growth() {
        let stack = reserved();
        assert_eq!(stack.classify_fault(stack.top()), FaultClass::Committed);
        assert_eq!(
            stack.classify_fault(stack.limit() - 1),
            FaultClass::Committed
        );
    }

    /// A fault in the terminal guard is the reservation being spent.
    #[test]
    fn test_classify_fault_in_the_terminal_guard_is_exhaustion() {
        let stack = reserved();
        assert_eq!(stack.classify_fault(stack.base()), FaultClass::Exhausted);
        assert_eq!(
            stack.classify_fault(stack.base() + stack.page() - 1),
            FaultClass::Exhausted
        );
    }

    /// A fault outside the reservation belongs to some other stack, or to none.
    #[test]
    fn test_classify_fault_outside_the_reservation_is_foreign() {
        let stack = reserved();
        assert_eq!(stack.classify_fault(stack.limit()), FaultClass::Foreign);
        assert_eq!(stack.classify_fault(0), FaultClass::Foreign);
    }

    /// A frame larger than a page faults several pages down at once; growth
    /// commits the whole span, not one page, or the re-executed instruction
    /// faults again immediately.
    #[test]
    fn test_grow_toward_commits_every_page_the_fault_skipped() {
        let mut stack = reserved();
        let page = stack.page();
        let before = stack.top();
        let fault = before - 3 * page - 1;
        let outcome = stack.grow_toward(fault);
        assert!(matches!(outcome, GrowOutcome::Grew { .. }));
        assert_eq!(
            stack.top(),
            fault & !(page - 1),
            "down to the faulting page"
        );
    }

    /// Growth stops at the terminal guard, so the page that detects exhaustion
    /// is never spent on a commit.
    #[test]
    fn test_grow_toward_never_commits_the_guard_page() {
        let mut stack = reserved();
        let floor = stack.base() + stack.page();
        // Walk the whole reservation down to the floor.
        loop {
            let next = stack.top() - stack.page();
            if next < floor {
                break;
            }
            assert!(matches!(
                stack.grow_toward(stack.top() - 1),
                GrowOutcome::Grew { .. }
            ));
        }
        assert_eq!(stack.top(), floor);
        assert!(matches!(
            stack.grow_toward(floor - 1),
            GrowOutcome::Exhausted { .. }
        ));
        assert_eq!(stack.top(), floor, "an exhausted growth commits nothing");
    }

    /// A fault above the boundary is not growth, and saying so is what stops the
    /// resolver from resuming forever.
    #[test]
    fn test_grow_toward_above_the_boundary_is_not_growth() {
        let mut stack = reserved();
        let top = stack.top();
        assert_eq!(stack.grow_toward(top), GrowOutcome::AlreadyCommitted);
        assert_eq!(
            stack.committed(),
            crate::stack::block::DEFAULT_INITIAL_COMMIT_BYTES
        );
    }

    /// Every spawned task shares one name, so a growth abort names the task by
    /// its handle too — on both of the ways a growth fails.
    #[test]
    fn test_growth_report_names_the_task_by_its_handle() {
        let exhausted = GrowthReport {
            task_name: "task",
            task_handle: 4242,
            stack_base: 0x1000,
            reserved: 8192,
            failure: GrowthFailure::Exhausted,
        };
        let refused = GrowthReport {
            failure: GrowthFailure::Refused { fault: 0x1800 },
            ..exhausted
        };
        for line in [exhausted.to_string(), refused.to_string()] {
            assert!(
                line.contains("task 'task' (handle 4242)"),
                "the abort does not say which task: {line}"
            );
            assert!(
                !line.starts_with(diag::RUNTIME_LINE_PREFIX),
                "the prefix is the abort's to add, or the line carries it twice: {line}"
            );
        }
        assert!(exhausted.to_string().contains("exhausted its stack"));
        assert!(refused
            .to_string()
            .contains("refused to commit the page at 0x1800"));
    }
}

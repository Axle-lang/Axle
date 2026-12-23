//! What a function's own frame needs in order to wait: nothing, a state
//! machine, or a stack of its own.
//!
//! The verdict alone. The suspension fact derives it over the call graph
//! (`axle_sema_facts::call::suspending`), and the shape walk names what a
//! machine cannot cut (`axle_sema_facts::call::suspending::uncuttable_wait`).

use core::fmt;

use crate::ids::FunctionId;

/// What one function's own frame needs, read on its natural body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameForm {
    /// Nothing on the frame waits: the body runs to its end on whatever stack
    /// calls it.
    RunsToCompletion,
    /// Every wait on the frame has a machine form: the body can be cut into a
    /// state machine whose frame lives on the heap.
    Machine,
    /// Some wait on the frame has no machine form, so the body keeps a stack
    /// of its own while it waits.
    NeedsStack(StackReason),
}

/// Why a frame that waits cannot be a state machine — the first reason found,
/// so a report names one site to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackReason {
    /// The function parks — it declares `@wait(parks)`, or the build learned
    /// it from a module it does not see — and the compiler holds no suspend
    /// form for it.
    ParksWithoutASuspendForm,
    /// The body waits where a machine cannot resume.
    UntransformableShape(ShapeBlocker),
    /// The frame reaches a call through a function value or into an imported
    /// body, which may wait in a way no machine form covers.
    ReachesAnUnnameableCall,
    /// The frame calls this body, which needs a stack of its own.
    CallsABodyThatNeedsAStack(FunctionId),
    /// A wait is reached through a call no `await` can stand in for.
    WaitsThroughAnUnawaitableCall(UnawaitableCall),
}

/// A call that reaches a wait and that a machine cannot turn into an `await`:
/// only a call naming one body whose receiver outlives the wait, or a parking
/// native with a twin, has a machine of its own to await.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnawaitableCall {
    /// A callee handed the address of a value the calling frame holds: a value
    /// type's method, or a function with a `mut` struct parameter.
    BorrowsCallersValue,
    /// A callee whose result no handle slot carries: a nullable or a function
    /// value ([`HirType::is_handle_portable`](crate::ty::HirType::is_handle_portable)).
    ResultCrossesNoHandle,
    /// A trait slot, which dispatches over every declarer at run time.
    TraitSlot,
    /// A constructor, run by an allocation.
    Constructor,
    /// A destructor or a release a scope exit runs.
    Teardown,
    /// A call the reader could not resolve to one function, yet whose reach
    /// waits.
    UnresolvedBody,
}

/// A wait the flat loop-and-dispatch machine cannot resume into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeBlocker {
    /// A wait inside a scope whose cleanup would run at every suspension: an
    /// `await`, or a call the machine would turn into one.
    AwaitInProtectedScope(ProtectedScope),
    /// Entering `synchronized`, whose monitor has no suspend form: the frame
    /// parks while another holder owns it.
    ParksOnAMonitor,
}

/// A scope whose cleanup runs at its exit, and so would replay at every
/// suspension of a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectedScope {
    /// A `try` carrying a `finally` block.
    TryFinally,
    /// A `synchronized` block, which releases its monitor at its exit.
    Synchronized,
    /// A `defer`, whose body runs at the scope's exit.
    Defer,
}

impl fmt::Display for ProtectedScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ProtectedScope::TryFinally => "try/finally",
            ProtectedScope::Synchronized => "synchronized",
            ProtectedScope::Defer => "defer",
        })
    }
}

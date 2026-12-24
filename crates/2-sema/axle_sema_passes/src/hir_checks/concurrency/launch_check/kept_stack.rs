//! Why a function keeps a stack, as the decision journal says it.
//!
//! Two passes file that reason: `launch_check` for every function that waits,
//! and `machine_clone` for the ones a `spawn` runs. One wording keeps their
//! lines comparable.

use axle_hir_core::verdict::{ShapeBlocker, StackReason, UnawaitableCall, Wait};

use axle_hir::program::HirProgram;

use axle_sema_decisions::Blocker;

/// A [`StackReason`] beside the program that names its callee.
pub(crate) struct KeptStack<'p> {
    pub(crate) program: &'p HirProgram,
    pub(crate) reason: StackReason,
}

impl KeptStack<'_> {
    /// The premise it lacks.
    pub(crate) fn blocker(&self) -> Blocker {
        match self.reason {
            StackReason::ParksWithoutASuspendForm => Blocker::ParksWithoutASuspendForm,
            StackReason::UntransformableShape(_) => Blocker::WaitWhereAMachineCannotResume,
            StackReason::ReachesAnUnnameableCall => Blocker::ReachesAnUnnameableCall,
            StackReason::CallsABodyThatNeedsAStack(_) => Blocker::CallsABodyThatNeedsAStack,
            StackReason::WaitsThroughAnUnawaitableCall(_) => Blocker::WaitsThroughAnUnawaitableCall,
        }
    }

    /// The same reason as a clause a report prints after a colon.
    pub(crate) fn words(&self) -> String {
        match self.reason {
            StackReason::ParksWithoutASuspendForm => "it parks and has no suspend form".to_string(),
            StackReason::UntransformableShape(ShapeBlocker::AwaitInProtectedScope(scope)) => {
                format!("it waits inside a `{scope}` block")
            }
            StackReason::UntransformableShape(ShapeBlocker::ParksOnAMonitor) => {
                "it enters `synchronized`, whose monitor has no suspend form".to_string()
            }
            StackReason::ReachesAnUnnameableCall => {
                "it reaches a call through a function value or into an imported body".to_string()
            }
            StackReason::CallsABodyThatNeedsAStack(callee) => {
                match self.program.try_function(callee) {
                    Some(c) if c.wait == Wait::Parks => {
                        format!("it calls `{}`, which parks with no suspend form", c.name)
                    }
                    Some(c) => format!("it calls `{}`, which keeps one", c.name),
                    None => "it calls a body that keeps one".to_string(),
                }
            }
            StackReason::WaitsThroughAnUnawaitableCall(call) => {
                let through = Self::unawaitable(call);
                format!("it waits through {through}, which no `await` can stand in for")
            }
        }
    }

    /// What kind of call that is.
    pub(crate) fn unawaitable(call: UnawaitableCall) -> &'static str {
        match call {
            UnawaitableCall::BorrowsCallersValue => {
                "a call handed the address of a value this frame holds"
            }
            UnawaitableCall::ResultCrossesNoHandle => {
                "a call whose result no task handle can carry"
            }
            UnawaitableCall::TraitSlot => "a trait slot",
            UnawaitableCall::Constructor => "a constructor",
            UnawaitableCall::Teardown => "a destructor or a release",
            UnawaitableCall::UnresolvedBody => "a call it cannot resolve",
        }
    }
}

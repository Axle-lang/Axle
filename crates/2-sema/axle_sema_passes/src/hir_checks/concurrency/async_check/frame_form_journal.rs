//! The decision journal's record of each frame form: whether a function whose
//! own frame waits can be a state machine, or keeps a stack, and why.
//!
//! Entry: one user function and the suspension fact. Exit: one line for a
//! plain function whose frame waits; a frame that runs to completion is not a
//! candidate, and an `async fn` is a machine by construction, so neither files
//! anything.

use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{FrameForm, ShapeBlocker, StackReason, UnawaitableCall, Wait};

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::call::suspending::SuspendingFrames;

const PASS: &str = "async_check";

/// File the frame form of `f`.
pub(super) fn file(program: &HirProgram, frames: &SuspendingFrames, f: &HirFunction) {
    if f.is_async {
        return;
    }
    let (outcome, words) = match frames.frame_form(f.id) {
        FrameForm::RunsToCompletion => return,
        FrameForm::Machine => (
            Outcome::Applied(Reason::EveryWaitHasAMachineForm),
            "can wait as a state machine: every wait has a machine form".to_string(),
        ),
        FrameForm::NeedsStack(reason) => (
            Outcome::Declined(blocker_of(reason)),
            format!("keeps a stack of its own: {}", words_of(program, reason)),
        ),
    };
    record(|| Decision {
        pass: PASS,
        function: Some(f.id),
        node: None,
        subject: Subject::FrameForm,
        outcome,
        detail: format!("`{}` {}", f.name, words),
    });
}

fn blocker_of(reason: StackReason) -> Blocker {
    match reason {
        StackReason::ParksWithoutASuspendForm => Blocker::ParksWithoutASuspendForm,
        StackReason::UntransformableShape(_) => Blocker::WaitWhereAMachineCannotResume,
        StackReason::ReachesAnUnnameableCall => Blocker::ReachesAnUnnameableCall,
        StackReason::CallsABodyThatNeedsAStack(_) => Blocker::CallsABodyThatNeedsAStack,
        StackReason::WaitsThroughAnUnawaitableCall(_) => Blocker::WaitsThroughAnUnawaitableCall,
    }
}

fn words_of(program: &HirProgram, reason: StackReason) -> String {
    match reason {
        StackReason::ParksWithoutASuspendForm => "it parks and has no suspend form".to_string(),
        StackReason::UntransformableShape(ShapeBlocker::AwaitInLoop) => {
            "it waits inside a loop".to_string()
        }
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
            match program.functions.iter().find(|c| c.id == callee) {
                Some(c) if c.wait == Wait::Parks => {
                    format!("it calls `{}`, which parks with no suspend form", c.name)
                }
                Some(c) => format!("it calls `{}`, which keeps one", c.name),
                None => "it calls a body that keeps one".to_string(),
            }
        }
        StackReason::WaitsThroughAnUnawaitableCall(call) => {
            let through = match call {
                UnawaitableCall::Method => "a value type's method",
                UnawaitableCall::TraitSlot => "a trait slot",
                UnawaitableCall::Constructor => "a constructor",
                UnawaitableCall::Teardown => "a destructor or a release",
                UnawaitableCall::UnresolvedBody => "a call it cannot resolve",
            };
            format!("it waits through {through}, which no `await` can stand in for")
        }
    }
}

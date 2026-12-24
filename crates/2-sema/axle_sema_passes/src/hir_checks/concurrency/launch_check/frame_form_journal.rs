//! The decision journal's record of each frame form: whether a function whose
//! own frame waits can be a state machine, or keeps a stack, and why.
//!
//! Filed here rather than at the machine clone: after `drop_insertion` the
//! frame form also sees the waits inside teardowns, and every waiting function
//! is judged, spawned or not, in a build that emits no code too.
//!
//! Entry: one user function and the suspension fact. Exit: one line for a
//! function whose frame waits; a frame that runs to completion is not a
//! candidate, and a clone is a machine already, so neither files anything.

use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::FrameForm;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_decisions::{record, Decision, Outcome, Subject};
use axle_sema_facts::call::suspending::SuspendingFrames;

use super::kept_stack::KeptStack;

const PASS: &str = "launch_check";

/// File the frame form of `f`.
pub(super) fn file(program: &HirProgram, frames: &SuspendingFrames, f: &HirFunction) {
    if f.is_machine() {
        return;
    }
    let (outcome, words) = match frames.frame_form(f.id) {
        FrameForm::RunsToCompletion => return,
        FrameForm::Machine => (
            Outcome::Applied(Reason::EveryWaitHasAMachineForm),
            "can wait as a state machine: every wait has a machine form".to_string(),
        ),
        FrameForm::NeedsStack(reason) => {
            let kept = KeptStack { program, reason };
            (
                Outcome::Declined(kept.blocker()),
                format!("keeps a stack of its own: {}", kept.words()),
            )
        }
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

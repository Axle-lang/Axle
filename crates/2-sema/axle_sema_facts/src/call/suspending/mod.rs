//! Which functions wait on their own frame, and what each needs in order to.
//!
//! A plain function that waits keeps its native frame while it does, and so
//! does everything that calls it on the same stack. [`derive`] climbs the
//! caller edges from the bodies that wait in their own right (`seed`), then
//! decides which of the reached frames must keep a stack (`stack_needs`). The
//! others can be cut into state machines, site by site (`site_wait`).
//!
//! A destructor or a handle's native release that a compiler-inserted teardown
//! runs is a call on the frame that holds the cleanup, and an edge of this graph
//! like any other. The fact is complete only on a program whose teardown
//! statements are inserted.
//!
//! # Which way "conservative" runs
//!
//! A call through a function value or into an imported body may wait or not, and
//! nothing here can tell. It never counts as a wait, since refusing every such
//! call would reject good programs, but it is kept as a set of its own: a frame
//! that reaches one keeps a stack, and
//! [`lets_another_task_run`](SuspendingFrames::lets_another_task_run) counts it.
//!
//! Entry: a lowered `HirProgram`, read-only. Exit: the answer, and the program
//! unchanged.

mod derive;
mod first_wait;
mod seed;
mod site_wait;
mod stack_needs;
#[cfg(test)]
mod suspend_form_tests;
#[cfg(test)]
mod twin_wait_tests;
mod uncuttable_wait;
mod waits;

pub use derive::{derive, derive_with_known_parks};
pub use first_wait::{FirstWait, WaitCause};
pub use site_wait::{cut_refusal, twin_of, SiteWait};

use std::collections::HashMap;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{FrameForm, StackReason};

use waits::FrameWaits;

/// The frames of one program that wait, and what each needs in order to.
#[derive(Debug)]
pub struct SuspendingFrames {
    waits: FrameWaits,
    /// The waiting functions that cannot be a machine, each with the reason.
    needs_stack: HashMap<FunctionId, StackReason>,
}

impl SuspendingFrames {
    /// Whether `fid` waits on its own frame, itself or through what it calls.
    /// `false` for an id this program does not hold.
    pub fn suspends(&self, fid: FunctionId) -> bool {
        self.waits.suspends(fid)
    }

    /// Whether another task may run before a call to `fid` returns, and store
    /// into what the caller proved: `fid` waits, or reaches a call this program
    /// cannot name.
    pub fn lets_another_task_run(&self, fid: FunctionId) -> bool {
        self.waits.lets_another_task_run(fid)
    }

    /// What `fid`'s own frame needs in order to wait, read on its natural body.
    /// An id this program does not hold runs to completion.
    pub fn frame_form(&self, fid: FunctionId) -> FrameForm {
        match (self.needs_stack.get(&fid), self.suspends(fid)) {
            (Some(&reason), _) => FrameForm::NeedsStack(reason),
            (None, true) => FrameForm::Machine,
            (None, false) => FrameForm::RunsToCompletion,
        }
    }
}

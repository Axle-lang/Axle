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
mod seed;
mod site_wait;
mod stack_needs;
#[cfg(test)]
mod suspend_form_tests;
mod uncuttable_wait;

pub use derive::{derive, derive_with_known_parks};
pub use site_wait::{can_be_cut, twin_of, SiteWait};

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{FrameForm, StackReason};

use crate::call::resolve::{CtorIndex, DtorIndex};

/// The frames of one program that wait, and what each needs in order to.
///
/// A state machine is in none of the sets: its waits belong to whoever awaits
/// it, so calling one never suspends the caller.
#[derive(Debug)]
pub struct SuspendingFrames {
    /// The functions that wait, or call something that does on their own frame.
    suspends: HashSet<FunctionId>,
    /// The functions whose own frame reaches a call this program cannot name.
    unnameable: HashSet<FunctionId>,
    /// The functions above that cannot be a machine, each with the first
    /// reason found.
    needs_stack: HashMap<FunctionId, StackReason>,
    /// The class → constructor index the graph resolved through, so the
    /// per-site readers resolve a constructor by the very same one.
    ctors: CtorIndex,
    /// The class → destructor index, for the per-site reading of a teardown.
    dtors: DtorIndex,
}

impl SuspendingFrames {
    /// Whether `fid` waits on its own frame, itself or through what it calls.
    /// `false` for an id this program does not hold.
    pub fn suspends(&self, fid: FunctionId) -> bool {
        self.suspends.contains(&fid)
    }

    /// Whether another task may run before a call to `fid` returns, and store
    /// into what the caller proved: `fid` waits, or reaches a call this program
    /// cannot name.
    pub fn lets_another_task_run(&self, fid: FunctionId) -> bool {
        self.suspends(fid) || self.unnameable.contains(&fid)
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

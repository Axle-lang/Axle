//! Which functions wait on their own frame: the half of the answer that needs no
//! verdict on stacks.
//!
//! `stack_needs` reads it to decide who keeps a stack, so it is a value of its
//! own, finished before that question is asked.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::query::destructors::DtorIndex;

use crate::call::resolve::CtorIndex;

/// The functions of one program that wait, or may.
///
/// A state machine is in neither set: its waits belong to whoever awaits it, so
/// calling one never suspends the caller.
#[derive(Debug)]
pub(super) struct FrameWaits {
    /// The functions that wait, or call something that does on their own frame.
    pub(super) waiting: HashSet<FunctionId>,
    /// The functions whose own frame reaches a call this program cannot name.
    pub(super) unnameable: HashSet<FunctionId>,
    /// The class → constructor index the graph resolved through, so the
    /// per-site readers resolve a constructor by the very same one.
    pub(super) ctors: CtorIndex,
    /// The class → destructor index, for the per-site reading of a teardown.
    pub(super) dtors: DtorIndex,
}

impl FrameWaits {
    /// Whether `fid` waits on its own frame, itself or through what it calls.
    pub(super) fn suspends(&self, fid: FunctionId) -> bool {
        self.waiting.contains(&fid)
    }

    /// Whether another task may run before a call to `fid` returns.
    pub(super) fn lets_another_task_run(&self, fid: FunctionId) -> bool {
        self.suspends(fid) || self.unnameable.contains(&fid)
    }
}

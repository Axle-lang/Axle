//! Which runtime entry a launch goes through, and what it hands that entry
//! beside the thunk and its argument block, read off the stamped `SpawnRuntime`.

use axle_common::abi::symbol;
use axle_hir_core::verdict::SpawnRuntime;

use crate::labels;

/// The runtime entry a spawn launches through and the label its call carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SpawnDoor {
    /// The catalogued runtime symbol.
    pub(super) symbol: &'static str,
    /// The IR label that says, in a dump, which backing the handle came from.
    pub(super) label: &'static str,
    /// What the entry runs.
    pub(super) entry: DoorEntry,
    /// Whether the entry also takes the release of a value nobody consumes.
    pub(super) release: DoorRelease,
}

impl SpawnDoor {
    /// The door a spawn goes through.
    ///
    /// Symbol, label and release leave here together: the entries' ABIs are
    /// close enough that a wrong one would still run.
    pub(super) fn of(runtime: SpawnRuntime) -> Self {
        match runtime {
            SpawnRuntime::Task => Self {
                symbol: symbol::TASK_SPAWN_RELEASING,
                label: labels::LL_TASK_SPAWN_CALL,
                entry: DoorEntry::Thunk,
                release: DoorRelease::Unclaimed,
            },
            SpawnRuntime::OsThread => Self {
                symbol: symbol::THREAD_SPAWN,
                label: labels::LL_THREAD_SPAWN_CALL,
                entry: DoorEntry::Thunk,
                release: DoorRelease::NotOwed,
            },
            SpawnRuntime::OsThreadCreated => Self {
                symbol: symbol::THREAD_CREATE,
                label: labels::LL_THREAD_CREATE_CALL,
                entry: DoorEntry::Thunk,
                release: DoorRelease::NotOwed,
            },
            SpawnRuntime::Coroutine => Self {
                symbol: symbol::CORO_LAUNCH,
                label: labels::LL_CORO_LAUNCH_CALL,
                entry: DoorEntry::Machine,
                release: DoorRelease::Unclaimed,
            },
        }
    }
}

/// What a launch door runs, which decides the arguments it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DoorEntry {
    /// A thunk that unpacks the argument block on the worker's stack.
    Thunk,
    /// A state machine, over the frame the launch built
    /// ([`super::machine_launch`]).
    Machine,
}

/// Whether a launch door is handed the release of an unconsumed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DoorRelease {
    /// The value reaches a handle a `.timeout` may give up on, so the runtime
    /// releases it once the task settles.
    Unclaimed,
    /// The worker releases a thread's value in place ([`super::discard`]).
    NotOwed,
}

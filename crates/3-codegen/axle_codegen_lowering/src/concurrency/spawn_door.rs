//! Which runtime entry a launch goes through, and what it hands that entry
//! beside the thunk and its argument block.
//!
//! Read off the stamped `SpawnRuntime` and `HirSpawn::unclaimed_release`:
//! the node's shape is never asked which backing it runs on.

use axle_common::abi::symbol;
use axle_common::IntBits;
use axle_hir_core::verdict::{AsyncDropKind, SpawnRuntime};

use axle_codegen_llvm_kernel::ir::{Int, Pointer};

use crate::alloc::dtor;
use crate::error::CodegenError;
use crate::{labels, ProgramCodegen};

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
    /// Every entry that runs a thunk takes it, the argument block and, last, the
    /// reclaim it calls if it refuses ([`super::refused_launch`]). The two
    /// thread entries are ABI-identical and the task entry differs only by the
    /// release pair it also takes, so a wrong door could still run and only the
    /// IR label says which backing a handle came from: symbol, label and the
    /// release the door takes leave here together.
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
    /// A task's value reaches a handle a `.timeout` may give up on; the
    /// runtime then releases it when the task settles.
    Unclaimed,
    /// A thread's value never reaches a handle: the worker releases it in
    /// place ([`super::discard`]).
    NotOwed,
}

/// The release pair a door that hands a value to a handle takes: the `ASYNC_DROP_*` discriminant of
/// the stamped kind and the class destructor beside it, null when there is
/// none — the pair a coroutine creation passes for its own result.
pub(super) fn unclaimed_release_args<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    release: Option<AsyncDropKind>,
) -> Result<(Int<'ctx>, Pointer<'ctx>), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let kind = cg.ir().const_exact(
        i64_ty,
        i128::from(AsyncDropKind::abi_discriminant_of(release)),
    )?;
    let result_dtor = dtor::fn_ptr_or_null(
        cg,
        release.and_then(AsyncDropKind::class),
        cg.pointer_type(),
    )?;
    Ok((kind, result_dtor))
}

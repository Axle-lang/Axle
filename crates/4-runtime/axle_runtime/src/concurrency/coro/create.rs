//! Registering a coroutine or a timer in the task table, and the
//! non-driving readiness peek on any handle in it.
//!
//! Entry: a machine codegen built, or a delay. Exit: a handle in the one
//! handle space; nothing runs until a consumer drives it.

use crate::handle_bind::{mint_handle, HandleOwner};
use crate::os_time::Monotonic;
use crate::refusal::{self, Door, Refusal};
use crate::spawn_args::axle_spawn_args_free;
use crate::task_table::TaskEntry;
use crate::thread::{file_into_tasks, with_tasks};

use super::types::{self, CoroTask, PARK_DEP, RESUMING};
use crate::coro_round;

/// Run the first segment of the coroutine `handle` on the caller's stack, up to
/// its first wait. Called once by the call site, right after
/// [`axle_coro_create`] returned `handle`; the outcome is filed under the handle,
/// so a body that throws before it waits surfaces at the `await`, never here.
///
/// # Safety
///
/// `handle` is the one [`axle_coro_create`] just returned on this thread: the
/// frame it names is whole and has not been resumed.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_start(handle: i64) {
    coro_round::start_one(handle);
}

/// Register a coroutine and return its `Future<T>` handle. Registering runs
/// nothing: the call site follows it with [`axle_coro_start`], and every later
/// `await` that enters the event loop advances the machine from where it
/// stopped.
///
/// `result_kind` is one of the `axle_common::abi::ASYNC_DROP_*`
/// discriminants codegen reads off sema's `HirFunction::async_result_drop`;
/// `result_dtor` is the resolved class destructor for the `SHARED`/`OWNED`
/// kinds (null when the class has none, or the kind doesn't use one). Together
/// they become the [`ResultDrop`](types::ResultDrop)
/// [`axle_coro_cancel`](super::axle_coro_cancel) runs on a
/// resolved-but-uncancelled result. The collector kind is a frame-slot release,
/// not a value's, so it decodes here as nothing to release.
///
/// # Safety
///
/// `resume` must be a valid state-machine function for the lifetime of the
/// handle; `frame` must point at a [`crate::spawn_args::axle_spawn_args_alloc`]
/// allocation of `frame_size` bytes whose word 0 is the state field.
/// Ownership of the frame transfers to the runtime. `result_dtor`, when
/// non-null, must be a valid `extern "C" fn(*mut u8)` for the process
/// lifetime — codegen only ever passes a resolved class `__dtor` or null.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_create(
    resume: extern "C" fn(*mut u8) -> i64,
    frame: *mut u8,
    frame_size: i64,
    frame_drops: *const u8,
    frame_drop_count: i64,
    result_kind: i64,
    result_dtor: Option<extern "C" fn(*mut u8)>,
) -> i64 {
    // The scheduler reads the `__state` word 0 on every resume, so a smaller
    // frame is refused here rather than read out of bounds there.
    if frame.is_null() || frame_size < 8 {
        // Ownership transferred at the call, so a refused frame is released here
        // rather than left for nobody to free; a null frame is a no-op.
        // SAFETY: a non-null `frame` is the pool block of `frame_size` bytes the
        // contract above requires, released exactly once.
        unsafe { axle_spawn_args_free(frame, frame_size) };
        refusal::raise(Door::AsyncCall, Refusal::FrameTooSmall);
        return 0;
    }
    // The value door: a frame slot decodes through `SlotDrop`, which wraps this
    // same classification, so a result and a slot's value share one rule.
    let result_drop = types::ResultDrop::from_abi(result_kind, result_dtor);
    let id = mint_handle(HandleOwner::current());
    file_into_tasks(|t| {
        t.insert_coro(
            id,
            CoroTask {
                resume,
                frame,
                frame_size,
                frame_drops,
                frame_drop_count,
                result_drop,
                running: false,
                blocked_on: None,
                cancel_requested: false,
            },
        )
    });
    id
}

/// Register a timer future (`Future<void>` resolving after `ms` milliseconds).
/// The event loop parks until the nearest deadline when nothing else is
/// runnable.
///
/// # Safety
///
/// No preconditions; `ms <= 0` resolves immediately.
#[no_mangle]
pub unsafe extern "C" fn axle_timer_create(ms: i64) -> i64 {
    let id = mint_handle(HandleOwner::current());
    file_into_tasks(|t| t.insert_timer(id, saturating_deadline(ms)));
    id
}

/// A deadline `ms` milliseconds from now, clamped at the representable end
/// rather than wrapping past it: `ms` is user-controlled, and a wrap would
/// resolve a huge delay at once. A non-positive delay is already past.
pub(crate) fn saturating_deadline(ms: i64) -> Monotonic {
    Monotonic::now().saturating_add_millis(ms.max(0) as u64)
}

/// Non-driving readiness peek: `true` when consuming the handle would not
/// block — a completed coroutine, an expired timer, a finished OS thread, a
/// published offload outcome, or a handle this table does not hold (unknown,
/// consumed, abandoned, or the running task's own), whose consume raises at
/// once. The machine's re-entry guard yields while this answers `false`.
///
/// `t.isAlive()` ([`crate::thread::axle_task_is_alive`]) differs on an absent
/// handle: ready here, not alive there.
///
/// # Safety
///
/// `handle` is read-only here; any `i64` is acceptable input.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_is_done(handle: i64) -> bool {
    let done = with_tasks(|t| match t.row(handle) {
        Some(TaskEntry::Done { .. }) => true,
        Some(TaskEntry::Timer { deadline }) => Monotonic::now() >= *deadline,
        Some(TaskEntry::Thread(jh)) => jh.is_finished(),
        Some(TaskEntry::Offload(slot)) => slot.is_finished(),
        // A peek drives none of these. A handoff's slot could answer, but ready
        // before the drain files the `Done` would send a consume to no entry.
        Some(TaskEntry::Io(_))
        | Some(TaskEntry::Coro(_))
        | Some(TaskEntry::Stackful(_))
        | Some(TaskEntry::OnLoan)
        | Some(TaskEntry::Handoff { .. }) => false,
        // Consumed, or minted on another thread's table: nothing here will ever
        // settle it, so a guard that waited would re-poll it forever. Ready is
        // the answer that reaches the consume, which raises the miss.
        None => true,
    })
    // No table is no row, and the same answer for the same reason: the consume
    // reads the same absence and raises.
    .unwrap_or(true);
    // A `false` check at a re-entry guard *during a resume* means the machine
    // is about to yield blocked on `handle`. Record it so the scheduler parks
    // the machine on `handle` rather than re-resuming it each round.
    // Harmless outside a resume (`RESUMING` is 0 for wait_for / sync-await).
    if !done && RESUMING.with(|r| r.get()) != 0 {
        PARK_DEP.with(|d| d.set(handle));
    }
    done
}

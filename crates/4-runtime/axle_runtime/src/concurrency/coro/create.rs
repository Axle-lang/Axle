//! Registering a coroutine or a timer in the task table, and the
//! non-driving readiness peek on any handle in it.
//!
//! Entry: a machine codegen built, or a delay. Exit: a handle in the one
//! handle space; nothing runs until a consumer drives it.

use crate::handle_bind::{mint_handle, HandleOwner};
use crate::os_time::Monotonic;
use crate::refusal::Door;
use crate::resume_cells::{NOT_RESUMING, NO_DEPENDENCY};
use crate::task_table::TaskEntry;
use crate::thread::{file_into_tasks, with_tasks};

use super::holder::Holder;
use super::primitive_wait::look_at;
use super::types::{self, CoroFrame, CoroOrigin, CoroTask, HandedArguments, PARK_DEP, RESUMING};

/// Register a coroutine and return its `Future<T>` handle. Registering runs
/// nothing: the call site follows it with [`axle_coro_start`], and every later
/// `await` that enters the event loop advances the machine from where it
/// stopped.
///
/// `result_kind` is one of the `axle_common::abi::SLOT_DROP_*`
/// discriminants codegen reads off sema's `HirFunction::machine_result_drop`;
/// `result_dtor` is the resolved class destructor for the `SHARED`/`OWNED`
/// kinds, or the function that releases an `ARRAY` (null when the class has
/// none, or the kind doesn't use one). Together
/// they become the [`ResultDrop`](types::ResultDrop)
/// [`axle_coro_cancel`](super::axle_coro_cancel) runs on a
/// resolved-but-uncancelled result. The collector kind is a frame-slot release,
/// not a value's, so it decodes here as nothing to release.
///
/// # Safety
///
/// `resume` must be a valid state-machine for the lifetime of the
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
    let frame = CoroFrame {
        resume,
        base: frame,
        size: frame_size,
        drops: frame_drops,
        drop_count: frame_drop_count,
        handed: HandedArguments::NONE,
    };
    // SAFETY: ownership transferred at the call and nothing has resumed it.
    let Some(frame) = (unsafe { frame.accepted_at(Door::MachineCall) }) else {
        return 0;
    };
    // The value door: a frame slot decodes through `SlotDrop`, which wraps this
    // same classification, so a result and a slot's value share one rule.
    let result_drop = types::ResultDrop::from_abi(result_kind, result_dtor);
    // Read before the table is borrowed: the caller may be a coroutine, whose
    // own holder is a row of that table.
    let origin = CoroOrigin::Called {
        caller: Holder::current(),
    };
    let id = mint_handle(HandleOwner::current());
    file_into_tasks(|t| t.insert_coro(id, CoroTask::unstarted(frame, origin, result_drop)));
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

/// The instant `ms` milliseconds from now, as a wait with a deadline carries it.
///
/// Read once, where the wait begins: a machine keeps it in its frame, so a
/// resume that finds nothing new waits for what is left rather than for the
/// whole time again.
///
/// # Safety
///
/// No preconditions; `ms <= 0` is an instant already past.
#[no_mangle]
pub unsafe extern "C" fn axle_deadline(ms: i64) -> i64 {
    saturating_deadline(ms).to_abi()
}

/// Whether consuming `handle` would not block — a completed coroutine, an
/// expired timer, a finished OS thread, a published offload outcome, or a handle
/// this table does not hold (unknown, consumed, abandoned, or the running task's
/// own), whose consume raises at once.
///
/// `t.isAlive()` ([`crate::thread::axle_task_is_alive`]) differs on an absent
/// handle: ready here, not alive there.
pub(crate) fn is_settled(handle: i64) -> bool {
    enum Peek {
        Settled(bool),
        /// The answer is the primitive's, asked with the table released.
        Look,
    }
    let peek = with_tasks(|t| match t.row(handle) {
        Some(TaskEntry::Done { .. }) => Peek::Settled(true),
        Some(TaskEntry::Timer { deadline }) => Peek::Settled(Monotonic::now() >= *deadline),
        Some(TaskEntry::Thread(jh)) => Peek::Settled(jh.is_finished()),
        Some(TaskEntry::Offload(slot)) => Peek::Settled(slot.is_finished()),
        Some(TaskEntry::PrimitiveWait(_)) => Peek::Look,
        // A peek drives none of these. A handoff's slot could answer, but ready
        // before the drain files the `Done` would send a consume to no entry.
        Some(TaskEntry::Io(_))
        | Some(TaskEntry::Coro(_))
        | Some(TaskEntry::Stackful(_))
        | Some(TaskEntry::OnLoan)
        | Some(TaskEntry::Handoff { .. }) => Peek::Settled(false),
        // Consumed, or minted on another thread's table: nothing here will ever
        // settle it, so a guard that waited would re-poll it forever. Ready is
        // the answer that reaches the consume, which raises the miss.
        None => Peek::Settled(true),
    })
    // No table is no row, and the same answer for the same reason: the consume
    // reads the same absence and raises.
    .unwrap_or(Peek::Settled(true));
    match peek {
        Peek::Settled(settled) => settled,
        Peek::Look => look_at(handle),
    }
}

/// The machine's re-entry guard: [`is_settled`], a `false` naming the
/// dependency the machine is about to yield on, so the round parks it there
/// rather than resume it again.
///
/// # Safety
///
/// `handle` is read-only here; any `i64` is acceptable input.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_is_done(handle: i64) -> bool {
    let settled = is_settled(handle);
    if !settled {
        yield_on(handle);
    }
    settled
}

/// The re-entry guard of a wait with a deadline: `true` once `handle` is
/// settled or `deadline`, an [`axle_deadline`], has passed. While it answers
/// `false` the machine is owed a wake by both.
///
/// # Safety
///
/// Both words are read-only here; any `i64` is acceptable input.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_is_done_by(handle: i64, deadline: i64) -> bool {
    let deadline = Monotonic::from_abi(deadline);
    let over = is_settled(handle) || Monotonic::now() >= deadline;
    if let Some(machine) = resuming() {
        with_tasks(|t| match over {
            true => t.forget_wake_at(deadline, machine),
            false => t.wake_at(deadline, machine),
        });
    }
    if !over {
        yield_on(handle);
    }
    over
}

/// Name `handle` as what the machine being resumed is about to yield on, unless
/// a look at a primitive already named what wakes it.
pub(crate) fn yield_on(handle: i64) {
    if resuming().is_none() {
        return;
    }
    PARK_DEP.with(|dependency| {
        if dependency.get() == NO_DEPENDENCY {
            dependency.set(handle);
        }
    });
}

/// Whether this thread is resuming a machine, which can yield where a plain
/// frame has to wait in place.
pub(crate) fn is_resuming() -> bool {
    resuming().is_some()
}

/// The machine being resumed on this thread, if any.
fn resuming() -> Option<i64> {
    let machine = RESUMING.with(|r| r.get());
    (machine != NOT_RESUMING).then_some(machine)
}

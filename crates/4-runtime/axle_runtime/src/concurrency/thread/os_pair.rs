//! `axle_thread_spawn` / `axle_thread_create` / `axle_thread_await` /
//! `axle_task_is_alive` — the OS thread behind `Thread::run` and
//! `Thread::create`, and the liveness peek every handle answers.

use crate::carrier_registry;
use crate::handle_bind::{mint_handle, HandleOwner};
use crate::os_time::Monotonic;
use crate::refusal::{self, Door, LaunchReclaim, Refusal};
use crate::spawn_latch::{mark_threads_spawned, retract_threads_spawned};
use crate::task::tcb::current_task_handle;
use crate::task_table::{TaskEntry, ThreadOutcome, UnstartedThread};
use crate::thread_finish::ThreadHandle;
use crate::{coro_scheduler, inbox, thread_names, thread_teardown};

use super::{file_into_tasks, with_tasks};

/// Spawn a new OS thread running `f(arg)` and return a handle usable
/// by [`axle_thread_await`]. `arg` is passed through verbatim; the thunk
/// is responsible for interpreting (or ignoring) the pointer.
///
/// # Safety
///
/// `f` must be a valid function pointer for the duration of the
/// spawned thread. If non-null, `arg` must point at a heap object
/// that stays live until the thread exits — by convention the thunk
/// calls `axle_spawn_args_free` on it before returning.
///
/// # When the OS refuses
///
/// A refusal (`RLIMIT_NPROC`, a pid cap…) raises `IllegalStateException` and
/// answers the sentinel `0`; codegen polls the slot right after the call, so a
/// program can catch it and back off. No handle is filed for a body that never
/// runs, and the args block goes back to `reclaim`: only the launching site
/// knows its size and what each argument is owed, so it hands over the
/// function that frees the one and releases the other. The platform
/// seam ([`crate::os_thread::spawn_then`]) answers `None` rather than
/// panicking across `extern "C"`.
#[no_mangle]
pub unsafe extern "C" fn axle_thread_spawn(
    f: extern "C" fn(*mut u8) -> i64,
    arg: *mut u8,
    reclaim: Option<extern "C" fn(*mut u8)>,
) -> i64 {
    let id = mint_handle(HandleOwner::current());
    let body = ThreadBody {
        entry: f,
        arg,
        reclaim: LaunchReclaim::new(reclaim),
    };
    if launch(Door::ThreadRun, id, body) {
        id
    } else {
        0
    }
}

/// Prepare `f(arg)` for an OS thread without starting it, and return the handle
/// [`start_created_thread`] starts — `Thread::create(f, args…)`.
///
/// Nothing is asked of the platform here, so nothing is refused: the thread's
/// creation is `run()`'s, and so is its refusal.
///
/// # Safety
///
/// As for [`axle_thread_spawn`], with the argument block kept live until the
/// thread started from this handle exits.
#[no_mangle]
pub unsafe extern "C" fn axle_thread_create(
    f: extern "C" fn(*mut u8) -> i64,
    arg: *mut u8,
    reclaim: Option<extern "C" fn(*mut u8)>,
) -> i64 {
    let id = mint_handle(HandleOwner::current());
    file_into_tasks(|t| {
        t.insert_unstarted_thread(
            id,
            UnstartedThread {
                entry: f,
                arg: arg as usize,
                reclaim: LaunchReclaim::new(reclaim),
            },
        )
    });
    id
}

/// Start the thread [`axle_thread_create`] prepared under `handle` — a
/// `Thread`'s `run()`.
///
/// Raises `IllegalStateException` when the handle names no thread waiting to
/// start: it was started already, or it names no created thread. A second
/// `run()` answered by a second launch would run one body twice over one
/// argument block the first run frees.
pub fn start_created_thread(handle: i64) {
    let Some(prepared) = with_tasks(|t| t.take_unstarted_thread(handle)).flatten() else {
        refusal::raise(Door::Run, Refusal::NotStartable);
        return;
    };
    let body = ThreadBody {
        entry: prepared.entry,
        arg: prepared.arg as *mut u8,
        reclaim: prepared.reclaim,
    };
    launch(Door::Run, handle, body);
}

/// What one OS-thread launch runs, and what gives its block back if the
/// platform refuses the thread.
struct ThreadBody {
    entry: extern "C" fn(*mut u8) -> i64,
    arg: *mut u8,
    reclaim: LaunchReclaim,
}

/// Launch `body` on an OS thread and file it under `id`; `false`, with the
/// block handed back and the refusal raised under `door`, when the platform
/// will not create the thread. `door` is the caller's because two constructs
/// launch: `Thread::run` and a created thread's `.run()`.
fn launch(door: Door, id: i64, body: ThreadBody) -> bool {
    let ThreadBody {
        entry: f,
        arg,
        reclaim,
    } = body;
    // Before the launch: the spawn carries it to the worker. The previous value
    // is kept for the refusal path.
    let announced = mark_threads_spawned();
    // A pointer is not `Send`; the target object is the thunk's contract.
    let arg_addr = arg as usize;
    let spawned = ThreadHandle::spawn(thread_names::WORKER, move || {
        // Before the body can spawn: a worker that booted the pool would be its
        // carrier 0 and take its borrowed tasks out with it when it ends.
        carrier_registry::mark_worker_thread();
        let p = arg_addr as *mut u8;
        let result = f(p);
        // The last point this worker's slot is readable; the joiner re-stashes.
        let exception = coro_scheduler::capture_pending();
        // Explicit, not a destructor: see `crate::lazy_slot`.
        thread_teardown::run();
        (result, exception)
    });
    let Some(jh) = spawned else {
        // A program that catches the raise stays on the single-threaded path.
        retract_threads_spawned(announced);
        reclaim.refuse(arg, door, Refusal::ThreadRefused);
        return false;
    };
    // The filing thread's loop polls this entry, so the body's end must wake it:
    // its park then waits on its inbox instead of on a poll tick.
    jh.watch_finish(inbox::current_inbox());
    file_into_tasks(|t| t.insert_plain(id, TaskEntry::Thread(jh)));
    true
}

/// Non-consuming liveness peek on a task handle, over every backing: `true`
/// while the handle has not settled, `false` once it has — or when it is
/// unknown, consumed or abandoned, which is an answer, not an error.
///
/// It records nothing, unlike [`crate::coro::axle_coro_is_done`], which the
/// machine's re-entry guard calls to park. It runs no step either, so a lent
/// task whose result a peer has posted but no step has filed is answered from
/// the inbox: a loop that only peeks would otherwise see it alive for ever.
///
/// # Safety
///
/// `handle` is read-only here; any i64 is acceptable input.
#[no_mangle]
pub unsafe extern "C" fn axle_task_is_alive(handle: i64) -> bool {
    // No table is the same answer as no entry: nothing of this thread's is
    // running under a handle it never filed.
    let filed = with_tasks(|t| match t.row(handle) {
        Some(TaskEntry::Done { .. }) => Some(false),
        Some(TaskEntry::Timer { deadline }) => Some(Monotonic::now() < *deadline),
        Some(TaskEntry::Thread(jh)) => Some(!jh.is_finished()),
        Some(TaskEntry::Offload(slot)) => Some(!slot.is_finished()),
        Some(TaskEntry::OnLoan) => Some(!completion_posted(handle)),
        // Registered and not settled.
        Some(TaskEntry::Coro(_))
        | Some(TaskEntry::Stackful(_))
        | Some(TaskEntry::Io(_))
        | Some(TaskEntry::PrimitiveWait(_))
        | Some(TaskEntry::Handoff { .. }) => Some(true),
        // A running task's block is out of the table, and the only task that
        // can be running is the one asking.
        None => None,
    })
    .flatten();
    let Some(alive) = filed else {
        return current_task_handle() == Some(handle);
    };
    alive
}

/// Whether the peer running `handle`'s lent task has posted its result to this
/// thread's inbox. A thread with no inbox was posted nothing.
fn completion_posted(handle: i64) -> bool {
    inbox::with_existing_inbox(|own| own.holds_completion(handle)).unwrap_or(false)
}

/// Wait for the task identified by `handle` to finish and return
/// its i64 result. Removes the entry on first call; a second call
/// (double-await) or a foreign handle raises `IllegalStateException`
/// rather than silently returning 0.
///
/// # Safety
///
/// `handle` must be a value previously returned by [`axle_thread_spawn`].
#[no_mangle]
pub unsafe extern "C" fn axle_thread_await(handle: i64) -> i64 {
    // Decide + remove under the borrow; raise/join happen after it is
    // released (the borrow must not be held across a `raise` or a `join`).
    enum Consumed {
        Join(ThreadHandle<ThreadOutcome>),
        WrongVerb,
        NeverStarted,
        Unknown,
    }
    let consumed = with_tasks(|map| match map.get(&handle) {
        Some(TaskEntry::Thread(_)) => {
            if let Some(TaskEntry::Thread(j)) = map.remove(&handle) {
                Consumed::Join(j)
            } else {
                Consumed::Unknown
            }
        }
        // Wrong verb: a coroutine future is awaited, not joined. Leave the
        // entry in place — a failed consumption attempt does not consume it.
        Some(_) => Consumed::WrongVerb,
        None if map.has_unstarted_thread(handle) => Consumed::NeverStarted,
        None => Consumed::Unknown,
    })
    // With no table the handle is by definition not one this thread minted,
    // which is the loud arm: it raises rather than returning a fabricated 0.
    .unwrap_or(Consumed::Unknown);
    let jh = match consumed {
        Consumed::Join(j) => j,
        Consumed::WrongVerb => {
            refusal::raise(Door::Join, Refusal::FutureHandle);
            return 0;
        }
        Consumed::NeverStarted => {
            refusal::raise(Door::Join, Refusal::NeverStarted);
            return 0;
        }
        Consumed::Unknown => {
            refusal::raise(Door::Join, Refusal::UnknownHandle);
            return 0;
        }
    };
    // A blocking join would hold a carrier thread the joined body may need.
    jh.wait_finished();
    match jh.join() {
        Ok((value, exception)) => {
            if let Some(exc) = exception {
                // SAFETY: this is the joiner thread, whose await site polls
                // the slot right after this call returns.
                unsafe { exc.restash() };
                return 0;
            }
            value
        }
        Err(_) => {
            refusal::raise(Door::Join, Refusal::ThreadPanicked);
            0
        }
    }
}

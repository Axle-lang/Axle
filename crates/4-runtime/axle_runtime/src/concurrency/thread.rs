//! Thread-based concurrency runtime.
//!
//! State-machine / event-loop async is the long-horizon goal —
//! the thread-based MVP here is the foundation it builds on.
//!
//! ## Surface
//!
//! Three `extern "C"` symbols the codegen talks to:
//!
//! ```text
//!   axle_thread_spawn(fn_ptr, arg_ptr)               -> i64 handle
//!   axle_thread_await(handle)                        -> i64 value
//!   axle_spawn_args_alloc(size) / axle_spawn_args_free(ptr, size)
//! ```
//!
//! The thunk signature is uniformly `extern "C" fn(*mut u8) -> i64`;
//! zero-arg callees receive a null `arg_ptr` and ignore it, multi-arg
//! callees see a pointer to a heap-allocated args struct which the
//! thunk unpacks, passes to the target, then frees. Return-type
//! adaptation happens on both sides via primitive casts — `bool` /
//! `i32` sign-extend into i64 before the spawn and truncate after the
//! await; `void` returns 0 and the caller discards.
//!
//! A `JoinHandle` per task is stashed in a process-wide table keyed
//! by a monotonic `i64` id. `axle_thread_await` removes the entry and
//! `.join()`s — double-await panics in debug, returns 0 in release.
//!
//! A `throw` inside the spawned function propagates to the joiner: the
//! worker captures its pending raise into a `Send` `StashedException`
//! ([`crate::coro_scheduler::capture_pending`]) and `axle_thread_await`
//! re-stashes it into the joiner's exception slot, where the await site's
//! post-call poll routes it to the enclosing `catch` — the same single
//! channel coroutines use. A Rust-level panic in the worker is distinct:
//! [`crate::os_thread::JoinHandle::join`] answers `Err(Panicked)` and
//! `axle_thread_await` raises it as an `IllegalStateException` at the join.

use std::sync::atomic::{AtomicI64, Ordering};

/// The single-threaded latch lives in [`crate::spawn_latch`]; the stdlib
/// reads it through this module, so the names resolve here unchanged.
pub use crate::spawn_latch::{
    mark_threads_spawned, retract_threads_spawned, threads_spawned, LatchBefore,
};
/// Re-export so all existing import sites (`coro.rs`, `coro_scheduler.rs`)
/// continue to resolve `crate::thread::TaskEntry` without change.
pub(crate) use crate::task_table::TaskEntry;

/// What a debugger and a profiler show for a thread a user program
/// `spawn`ed. One name for all of them: they run whatever the program
/// asked for, and there is nothing per-thread to say that the handle does
/// not say better.
const WORKER_THREAD_NAME: &str = "axle-worker";

thread_local! {
    /// This thread's async task registry. Populated by [`axle_thread_spawn`] /
    /// `axle_coro_create` on THIS thread, drained by the matching consumption
    /// verb. The entry is removed on the first successful consumption; a second
    /// one sees an absent key and raises `IllegalStateException` (covers both
    /// "unknown handle" and "double-consume" dynamically).
    ///
    /// **Thread-local, not global** — each thread runs an independent event
    /// loop (its own reactor in [`crate::io_poller`], its own runnable queue),
    /// so handles never cross threads: a handle minted on thread A is absent
    /// from thread B's table → a clean throw, never a data race or aliasing
    /// (the global monotonic [`next_handle`] guarantees no two threads mint the
    /// same id). This is what makes the thread-per-core model lock-free between
    /// loops. `E0729` already forbids a `Task`/`Future` handle from crossing a
    /// `spawn` boundary at compile time; the runtime miss is the backstop.
    /// In a [`LazySlot`](crate::lazy_slot::LazySlot) rather than held
    /// directly: the table owns live `JoinHandle`s, so it has a
    /// destructor, and a thread-local that must be dropped costs every
    /// binary its floor (see [`crate::lazy_slot`]). [`teardown`] releases
    /// it at the end of the thread body.
    static TASKS: crate::lazy_slot::LazySlot<crate::task_table::TaskTable> =
        const { crate::lazy_slot::LazySlot::new() };
}

/// Release this thread's task table. Called by
/// [`crate::thread_teardown::run`], after the body has run and therefore
/// after every handle this thread minted has been consumed or abandoned.
pub(crate) fn teardown() {
    TASKS.with(|s| s.clear());
}

/// Monotonic handle allocator — **global** across all threads. Starts at `1`
/// (`0` is the "never spawned" sentinel). Global so no two per-thread tables
/// can mint the same handle: a wrong-thread use is a clean absent-key throw,
/// never an aliasing corruption.
static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);

/// Run `f` with exclusive access to THIS thread's task table. Per-thread, so
/// no lock is taken — a plain borrow. The closure must not re-enter
/// [`with_tasks`] (a syscall, a native callback, or a coroutine `resume` — all
/// of which may touch the table — must run with the borrow released; every
/// call site already drops its borrow before such a call).
///
/// `None` means this thread has no task table. [`TASKS`] is `const`-built and
/// carries no destructor, so its storage always answers and the case does not
/// arise — but the answer has to be *reported* rather than asserted. The
/// assertion is `LocalKey::with`'s own, and it is a `std` entry point: whenever
/// `R` carries a niche the optimiser cannot prove impossible — an enum, an
/// `io::Result`, a pointer — the unreachable arm survives as a call, and the
/// linker follows that edge into `std` in every program the compiler produces
/// (`.claude/roadmap/perf.md` §6.9).
///
/// So each caller names the answer it gives with no table, and the direction
/// each one runs is written at the call site. A caller that only *files*
/// something uses [`file_into_tasks`], which carries that reasoning once.
pub(crate) fn with_tasks<R>(f: impl FnOnce(&mut crate::task_table::TaskTable) -> R) -> Option<R> {
    TASKS
        .try_with(|slot| slot.with(crate::task_table::TaskTable::default, f))
        .ok()
}

/// File `f`'s effect into this thread's task table, or drop it.
///
/// The drop is the honest answer for a caller that only writes: the handle the
/// effect concerns then reads as **absent** to the consuming verb, and every
/// consuming verb answers an absent key by raising `IllegalStateException` —
/// so the failure is loud at the point a program can catch it, never a park
/// that never ends. And what is dropped is a widened `i64` with no `Drop` of
/// its own, which makes the loss a leak and never a double free.
///
/// A caller that must *observe* the miss uses [`with_tasks`] directly.
pub(crate) fn file_into_tasks<R>(f: impl FnOnce(&mut crate::task_table::TaskTable) -> R) {
    let _unfiled = with_tasks(f);
}

/// Allocate a fresh task handle. Shared by thread spawn and coroutine
/// creation so the two worlds can never alias a handle. Aborts on
/// wrap-around (see the comment in [`axle_thread_spawn`]).
pub(crate) fn next_handle() -> i64 {
    let id = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    if id < 0 {
        std::process::abort();
    }
    id
}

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
/// Thread creation fails on a real limit — `RLIMIT_NPROC`, an exhausted
/// address space, a container's pid cap. The refusal is raised as an
/// `IllegalStateException` into this thread's exception slot, and the
/// sentinel handle `0` is answered: codegen polls the slot right after the
/// spawn call, so the raise reaches the enclosing `catch` before the handle
/// is used, and a program that hits a thread limit can back off rather than
/// die. Two things follow from the ABI rather than from the failure:
///
/// - no handle is filed for a body that will never run — `axle_thread_await`
///   would block on it forever;
/// - the args block cannot be released here. `axle_spawn_args_free` needs the
///   `size` that allocated it, and only the thunk — which never runs — holds
///   it. One leaked block on a path the process is already failing on is the
///   safe direction against a free of the wrong length.
///
/// `std::thread::spawn` is not on this path: it **panics** on refusal, and an
/// unwind crossing `extern "C"` is undefined behaviour, which is why the
/// platform seam ([`crate::os_thread::spawn`]) answers `None` instead.
#[no_mangle]
pub unsafe extern "C" fn axle_thread_spawn(f: extern "C" fn(*mut u8) -> i64, arg: *mut u8) -> i64 {
    // The counter is `AtomicI64` because handle 0 doubles as a "never
    // spawned" sentinel. After `i64::MAX` spawns the counter wraps to
    // a negative value and the next pair of handles would alias the
    // sentinel range — a silent ID collision that's harder to debug
    // than an abort. Real workloads will never hit this branch, but
    // the silent-corruption case is the dangerous one.
    let id = next_handle();
    // Announce multi-threading BEFORE the thread is launched, with
    // `Release` ordering. From here on every collection-handle
    // access (in any thread) takes the locked path — the spawned
    // thread can only observe `true` (the `thread::spawn` below is
    // a happens-before edge), and this thread, having done the
    // store itself, sees `true` on its own subsequent reads. What the
    // latch held is kept for the refusal path below.
    let announced = mark_threads_spawned();
    // Pointers aren't `Send`; launder through `usize` and reconstitute
    // on the worker side. Safety of the target object is the thunk /
    // caller's contract.
    let arg_addr = arg as usize;
    let spawned = crate::os_thread::spawn(WORKER_THREAD_NAME, move || {
        let p = arg_addr as *mut u8;
        let result = f(p);
        // A `throw` inside the spawned function arms THIS worker thread's
        // exception slot and returns normally (the polling model). The slot
        // dies with the worker, so capture the raise here — at the only point
        // it is still readable — into a `Send` `StashedException` the joiner
        // re-stashes. Without this channel the throw is lost (the awaiter's
        // `catch` never fires).
        let exception = crate::coro_scheduler::capture_pending();
        // Everything this worker cached per-thread is returned here, at
        // the last point the thread still exists. The alternative is a
        // destructor on each thread-local, and a thread-local with drop
        // glue emits a TLS teardown callback the PE's TLS directory makes
        // a linker root — one that reaches std's panic printer, in every
        // binary the compiler produces, because the edge is followed at
        // link time (`.claude/roadmap/perf.md` §6.9). The runtime creates this
        // thread, so it has a point of its own to free at; the main
        // thread needs none, since process exit reclaims the same memory.
        crate::thread_teardown::run();
        (result, exception)
    });
    let Some(jh) = spawned else {
        // The platform refused the thread. A handle whose work will never
        // run must not be filed: `axle_thread_await` would block on a body
        // that does not exist, so the caller is told at the spawn instead.
        //
        // The announcement is withdrawn first: a program that catches the
        // raise and stays single-threaded would otherwise pay the locked
        // path for the rest of the process, for a thread that never ran.
        retract_threads_spawned(announced);
        //
        // `arg` is leaked rather than freed. Its size lives in the thunk, not
        // here, and `axle_spawn_args_free` needs it — so the choice is a leak
        // of one args block on a path the process is already failing on,
        // against a free of the wrong length. The leak is the safe direction.
        crate::marshal::raise(
            axle_common::lang::exception_name::ILLEGAL_STATE,
            "axle_thread_spawn: the operating system refused to create a thread",
        );
        return 0;
    };
    file_into_tasks(|t| t.insert_plain(id, TaskEntry::Thread(jh)));
    id
}

/// Non-consuming liveness peek on a task handle. `true` while the
/// worker thread is still running; `false` once it finished — or
/// when the handle is unknown / already joined (a consumed task is
/// by definition no longer alive, so the missing-key case is an
/// answer, not an error).
///
/// # Safety
///
/// `handle` is read-only here; any i64 is acceptable input.
#[no_mangle]
pub unsafe extern "C" fn axle_task_is_alive(handle: i64) -> bool {
    // No table is the same answer as no entry: nothing of this thread's is
    // running under a handle it never filed.
    with_tasks(|t| match t.get(&handle) {
        Some(TaskEntry::Thread(jh)) => !jh.is_finished(),
        // A coroutine isn't an OS thread — nothing is "running" until
        // the event loop advances it. The Task surface (`.isAlive()`)
        // can't reach these handles anyway (they type as `Future<T>`).
        Some(TaskEntry::Coro(_))
        | Some(TaskEntry::Done { .. })
        | Some(TaskEntry::Timer { .. })
        | Some(TaskEntry::Io(_))
        | Some(TaskEntry::Offload(_))
        | None => false,
    })
    .unwrap_or(false)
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
    use axle_common::lang::exception_name as exception_class_name;
    // Decide + remove under the borrow; raise/join happen after it is
    // released (the borrow must not be held across a `raise` or a `join`).
    enum Consumed {
        Join(crate::os_thread::JoinHandle<crate::task_table::ThreadOutcome>),
        WrongVerb,
        Unknown,
    }
    let consumed = with_tasks(|map| match map.get(&handle) {
        Some(TaskEntry::Thread(_)) => match map.remove(&handle) {
            Some(TaskEntry::Thread(j)) => Consumed::Join(j),
            // Just observed as Thread under the same borrow — unreachable.
            _ => Consumed::Unknown,
        },
        // Wrong verb: a coroutine future is awaited, not joined. Leave the
        // entry in place — a failed consumption attempt does not consume it.
        Some(_) => Consumed::WrongVerb,
        None => Consumed::Unknown,
    })
    // With no table the handle is by definition not one this thread minted,
    // which is the loud arm: it raises rather than returning a fabricated 0.
    .unwrap_or(Consumed::Unknown);
    let jh = match consumed {
        Consumed::Join(j) => j,
        Consumed::WrongVerb => {
            crate::marshal::raise(
                exception_class_name::ILLEGAL_STATE,
                "axle_thread_await: handle is an async Future — use `await`, not `.join()`",
            );
            return 0;
        }
        Consumed::Unknown => {
            crate::marshal::raise(
                exception_class_name::ILLEGAL_STATE,
                "axle_thread_await: unknown or already-joined handle",
            );
            return 0;
        }
    };
    match jh.join() {
        Ok((value, exception)) => {
            if let Some(exc) = exception {
                // SAFETY: re-stash on the joiner thread — mirror of the
                // coroutine `Done` path in `coro::consume`. A native throw is
                // rebuilt from its owned message snapshot (the per-thread
                // placeholder it aliased on the worker is gone); a user heap
                // exception is re-thrown by its independently-owned pointer.
                // The await site's post-call poll then routes it to the
                // enclosing `catch`.
                unsafe {
                    match &exc.native_message {
                        Some(bytes) => crate::exception::restash_native(bytes, exc.class_id),
                        None => crate::exception::__axle_throw(exc.ptr, exc.class_id),
                    }
                }
                return 0;
            }
            value
        }
        Err(_) => {
            crate::marshal::raise(
                exception_class_name::ILLEGAL_STATE,
                "axle_thread_await: spawned thread panicked",
            );
            0
        }
    }
}

/// Count of outstanding (spawned but not yet awaited) tasks.
/// Exposed for tests.
#[doc(hidden)]
pub fn live_task_count() -> usize {
    // A thread with no table holds no tasks.
    with_tasks(|t| t.len()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn_args::{axle_spawn_args_alloc, axle_spawn_args_free};

    extern "C" fn returns_42(_arg: *mut u8) -> i64 {
        42
    }

    extern "C" fn reads_i32_arg(arg: *mut u8) -> i64 {
        // Treat `arg` as a `*mut i32` and return its value widened.
        // Matches the codegen pattern for `spawn fn(i32)`.
        unsafe { (*(arg as *const i32)) as i64 }
    }

    #[test]
    fn spawn_returns_monotonically_increasing_handles() {
        unsafe {
            let h1 = axle_thread_spawn(returns_42, std::ptr::null_mut());
            let h2 = axle_thread_spawn(returns_42, std::ptr::null_mut());
            assert!(h2 > h1, "{} should be > {}", h2, h1);
            axle_thread_await(h1);
            axle_thread_await(h2);
        }
    }

    #[test]
    fn await_retrieves_return_value() {
        unsafe {
            let h = axle_thread_spawn(returns_42, std::ptr::null_mut());
            assert_eq!(axle_thread_await(h), 42);
        }
    }

    #[test]
    fn spawn_with_arg_pointer_round_trips() {
        unsafe {
            let buf = axle_spawn_args_alloc(4);
            *(buf as *mut i32) = 123;
            let h = axle_thread_spawn(reads_i32_arg, buf);
            let got = axle_thread_await(h);
            assert_eq!(got, 123);
            axle_spawn_args_free(buf, 4);
        }
    }

    #[test]
    fn many_concurrent_tasks_all_resolve() {
        unsafe {
            let handles: Vec<i64> = (0..32)
                .map(|_| axle_thread_spawn(returns_42, std::ptr::null_mut()))
                .collect();
            let mut sum = 0i64;
            for h in handles {
                sum += axle_thread_await(h);
            }
            assert_eq!(sum, 42 * 32);
        }
    }

    #[test]
    fn unknown_handle_returns_zero_without_panicking() {
        unsafe {
            let bogus = i64::MAX - 1;
            assert_eq!(axle_thread_await(bogus), 0);
        }
    }
}

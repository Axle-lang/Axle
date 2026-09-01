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
//! `std::thread::Result::Err` surfaces as an `IllegalStateException` raised
//! at the join.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::thread;

/// Re-export so all existing import sites (`coro.rs`, `coro_scheduler.rs`)
/// continue to resolve `crate::thread::TaskEntry` without change.
pub(crate) use crate::task_table::TaskEntry;

/// `true` once the process has spawned at least one OS thread.
///
/// Flipped (and never cleared) by [`axle_thread_spawn`] *before* the
/// thread is launched. Single-threaded programs leave it `false`
/// forever — `axle_stdlib`'s collection handles read it to skip
/// `Mutex` locking entirely while the process is provably
/// single-threaded (see `handles::with_mut`). Once a thread is
/// spawned, all collection access falls back to real locking, so
/// the fast path is only ever taken when no second thread can
/// exist to race with.
static THREADS_SPAWNED: AtomicBool = AtomicBool::new(false);

/// Read the [`THREADS_SPAWNED`] flag. `Acquire` so a reader that
/// sees `true` also sees every write made before the corresponding
/// `spawn` (which stored the flag with `Release`).
pub fn threads_spawned() -> bool {
    #[cfg(test)]
    if let Some(forced) = test_override::get() {
        return forced;
    }
    THREADS_SPAWNED.load(Ordering::Acquire)
}

/// Latch [`THREADS_SPAWNED`] to `true`. Any code that creates an OS thread
/// calls this — `axle_thread_spawn` and the offload worker pool alike — so the
/// single-threaded fast paths that elide synchronisation (`handles::with_mut`,
/// the thread-local `frame_pool`) stop doing so before a second thread runs.
/// `Release` so a reader that sees `true` also sees the thread's creation.
pub fn mark_threads_spawned() {
    THREADS_SPAWNED.store(true, Ordering::Release);
}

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
    static TASKS: std::cell::RefCell<crate::task_table::TaskTable> =
        std::cell::RefCell::new(crate::task_table::TaskTable::default());
}

/// Monotonic handle allocator — **global** across all threads. Starts at `1`
/// (`0` is the "never spawned" sentinel). Global so no two per-thread tables
/// can mint the same handle: a wrong-thread use is a clean absent-key throw,
/// never an aliasing corruption.
static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);

/// Run `f` with exclusive access to THIS thread's task table. Per-thread, so
/// no lock is taken — a plain `RefCell` borrow. The closure must not re-enter
/// [`with_tasks`] (a syscall, a native callback, or a coroutine `resume` — all
/// of which may touch the table — must run with the borrow released; every
/// call site already drops its lock before such a call, the invariant the
/// former non-reentrant `Mutex` also required).
pub(crate) fn with_tasks<R>(f: impl FnOnce(&mut crate::task_table::TaskTable) -> R) -> R {
    TASKS.with(|t| f(&mut t.borrow_mut()))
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
/// address space, a container's pid cap — and the refusal is unrecoverable
/// *at this boundary*, for two reasons that are properties of the ABI rather
/// than of the failure:
///
/// - the signature answers a bare handle, so there is no value that means
///   "no thread"; handle `0` is the never-spawned sentinel, and codegen emits
///   the spawn site's handle use unconditionally;
/// - the args block cannot be released here. `axle_spawn_args_free` needs the
///   `size` that allocated it, and only the thunk — which never runs — holds
///   it. Answering a sentinel would leak that block on the very path taken
///   when the process is already out of resources.
///
/// So the refusal aborts with a diagnostic naming the OS error, the same
/// contract [`axle_spawn_args_alloc`] takes on an allocator failure and
/// [`next_handle`] on handle exhaustion. What this replaces is worse than an
/// abort and not a choice: `std::thread::spawn` **panics** on refusal, and an
/// unwind crossing `extern "C"` is undefined behaviour.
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
    // store itself, sees `true` on its own subsequent reads.
    mark_threads_spawned();
    // Pointers aren't `Send`; launder through `usize` and reconstitute
    // on the worker side. Safety of the target object is the thunk /
    // caller's contract.
    let arg_addr = arg as usize;
    let spawned = thread::Builder::new().spawn(move || {
        let p = arg_addr as *mut u8;
        let result = f(p);
        // A `throw` inside the spawned function arms THIS worker thread's
        // exception slot and returns normally (the polling model). The slot
        // dies with the worker, so capture the raise here — at the only point
        // it is still readable — into a `Send` `StashedException` the joiner
        // re-stashes. Without this channel the throw is lost (the awaiter's
        // `catch` never fires).
        let exception = crate::coro_scheduler::capture_pending();
        (result, exception)
    });
    let jh = match spawned {
        Ok(jh) => jh,
        Err(e) => crate::diag::abort_with_diag(format_args!(
            "Axle runtime: the OS refused to create a thread ({e})"
        )),
    };
    with_tasks(|t| t.insert_plain(id, TaskEntry::Thread(jh)));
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
        Join(std::thread::JoinHandle<crate::task_table::ThreadOutcome>),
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
    });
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
    with_tasks(|t| t.len())
}

/// 8-byte-aligned raw heap allocation used by the codegen to ferry
/// an args struct from a spawn site into its worker thread. Mirror
/// of `std::alloc::alloc` with a C-stable signature.
///
/// # Safety
///
/// `size` must be `> 0`. Returned pointer must be freed exactly once
/// via [`axle_spawn_args_free`] with the same `size`.
#[no_mangle]
pub unsafe extern "C" fn axle_spawn_args_alloc(size: i64) -> *mut u8 {
    if size <= 0 {
        return std::ptr::null_mut();
    }
    // SAFETY: `size > 0` (checked); the pool hands back a block of
    // exactly `size` bytes, recycling a thread-local parked one when
    // available and falling through to `std::alloc` otherwise.
    let p = crate::frame_pool::alloc(size as usize);
    if p.is_null() {
        // Codegen writes through this block immediately (the `__state`
        // store), so a null would be an unconditional segfault. An
        // allocator failure here is unrecoverable — abort
        // deterministically, the same contract as `next_handle`'s
        // overflow guard, rather than hand back a null.
        crate::diag::abort_with_diag(format_args!(
            "Axle runtime: out of memory allocating a {size}-byte coroutine/spawn frame"
        ));
    }
    p
}

/// Pair of [`axle_spawn_args_alloc`]. `size` must match the original alloc.
///
/// # Safety
///
/// `ptr` must have been returned by [`axle_spawn_args_alloc`] with the same
/// `size`, and must not have been freed already. Null pointers are a
/// no-op.
#[no_mangle]
pub unsafe extern "C" fn axle_spawn_args_free(ptr: *mut u8, size: i64) {
    if ptr.is_null() || size <= 0 {
        return;
    }
    // SAFETY: `ptr` came from `axle_spawn_args_alloc` (→ the pool) with
    // this exact `size`; the caller relinquishes ownership. The pool
    // parks it for reuse or releases it when its bucket is full.
    crate::frame_pool::free(ptr, size as usize);
}

/// Tear down a finished or cancelled coroutine frame: free its owned
/// `AxleString` fields, then release the shell. The single teardown path —
/// shared by completion, exception, and cancellation — so an owned string
/// built in an `async fn` is never leaked and the order is fixed in one place.
///
/// `offsets` (length `count`) are byte-offsets into `frame` of `*const c_char`
/// slots: codegen nulls them at frame creation and the body assigns them, so
/// an unset slot frees null (a no-op).
///
/// # Safety
/// `frame`/`frame_size` came from `axle_spawn_args_alloc`; `offsets`/`count`
/// are the codegen descriptor for this frame. Run exactly once per frame.
pub(crate) unsafe fn teardown_coro_frame(
    frame: *mut u8,
    frame_size: i64,
    offsets: *const i64,
    count: i64,
) {
    if !frame.is_null() && !offsets.is_null() && count > 0 {
        for i in 0..count as usize {
            let off = *offsets.add(i);
            // Bound each offset against the frame: a corrupt or drifted
            // descriptor whose `off` lands outside the allocation would
            // make `frame.add(off)` an out-of-bounds pointer and the
            // following `axle_string_free(*slot)` a free of an arbitrary
            // address. An owned-string slot is a `*const c_char` (8 bytes),
            // so the slot is in-bounds only when `off + 8 <= frame_size`.
            // An out-of-range offset is skipped, not dereferenced. `checked_add`
            // guards the `off + 8` against an `i64` overflow: an `off` near
            // `i64::MAX` (the very corruption this defends against) would
            // otherwise wrap negative and slip past the `<= frame_size` test.
            if off >= 0 && off.checked_add(8).is_some_and(|end| end <= frame_size) {
                let slot = frame.add(off as usize) as *mut *const std::os::raw::c_char;
                crate::marshal::axle_string_free(*slot);
                *slot = std::ptr::null();
            }
        }
    }
    axle_spawn_args_free(frame, frame_size);
}

/// Per-thread override of [`threads_spawned`] for unit tests only.
///
/// `THREADS_SPAWNED` is a process-global latch that never clears, so a
/// test that depends on a specific value cannot rely on it under parallel
/// test execution (a sibling test's `spawn` flips it permanently). The
/// override is thread-local, so one test pins the value it needs on its
/// own thread without disturbing any other.
#[cfg(test)]
pub(crate) mod test_override {
    use std::cell::Cell;

    thread_local! {
        static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
    }

    pub(crate) fn get() -> Option<bool> {
        FORCED.with(Cell::get)
    }

    /// RAII guard that pins `threads_spawned()` to `value` on this thread
    /// and restores the previous override on drop.
    pub(crate) struct Guard(Option<bool>);

    pub(crate) fn force(value: bool) -> Guard {
        let prev = FORCED.with(|c| c.replace(Some(value)));
        Guard(prev)
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            FORCED.with(|c| c.set(self.0));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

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
    fn raw_alloc_zero_size_returns_null() {
        unsafe {
            assert!(axle_spawn_args_alloc(0).is_null());
            assert!(axle_spawn_args_alloc(-1).is_null());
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

    #[test]
    fn test_teardown_ignores_offset_past_frame_end() {
        // A drifted descriptor whose offset lands at/after the frame end
        // (or whose slot would straddle the boundary) must be skipped, not
        // dereferenced — otherwise `axle_string_free` would free an
        // arbitrary address. The frame here holds no real owned strings;
        // every offset is out of range, so teardown must touch none of
        // them and simply release the shell without crashing.
        unsafe {
            let frame_size = 16i64;
            let frame = axle_spawn_args_alloc(frame_size);
            assert!(!frame.is_null());
            // Zero the frame so any erroneously-followed slot would read a
            // null pointer (a benign free) rather than garbage — keeps the
            // test about the bound, not about heap contents.
            std::ptr::write_bytes(frame, 0, frame_size as usize);
            // off == frame_size: slot fully past the end.
            // off == frame_size - 4: slot (8 bytes) straddles the end.
            // off way past the end: clearly out of bounds.
            let offsets: [i64; 3] = [frame_size, frame_size - 4, 1_000_000];
            // Must not panic, segfault, or free out-of-bounds; it only
            // releases the frame shell.
            teardown_coro_frame(frame, frame_size, offsets.as_ptr(), offsets.len() as i64);
        }
    }
}

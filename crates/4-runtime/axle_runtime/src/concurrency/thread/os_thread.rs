//! OS threads — the single seam between this runtime and the platform's
//! thread API.
//!
//! `std::thread::spawn` is not used in production code; that is why this module
//! exists. It registers a thread-local **with a destructor**
//! (`std::thread::spawnhook::ChildSpawnHooks`), and a thread-local that must be
//! dropped makes the compiler emit a TLS teardown callback the PE's TLS
//! directory references: a linker root `/OPT:REF` cannot discard, reaching std's
//! panic hook, the backtrace printer and the symbol demangler. A `staticlib`
//! fuses its codegen units, so naming `std::thread::spawn` anywhere in this
//! crate puts all of that in *every* binary the compiler produces. Test code may
//! still name it: `#[cfg(test)]` items are not in the shipped archive.
//!
//! What is reproduced is what the runtime uses of `JoinHandle`: run a closure on
//! a new thread, publish its value, let one joiner take it, tell a caller
//! whether it has finished, report a panicked body as a failure rather than a
//! value (in an unwinding profile; the shipped archives abort on a panic), and
//! run a caller's hook once the end is published.
//!
//! **A leaf of the crate.** It imports the raw locks and the readers that prime
//! the process's environment, and nothing from `wait`, `blocker`, the carrier
//! modules, `task` or `handle_bind`: the runtime's own waiting rests on the
//! threads made here, so an edge back would be a cycle. What a caller owes a
//! body's end (a wake for a waiter, a nudge for the thread that filed it) is the
//! hook of [`spawn_then`], used by `thread_finish`.
//!
//! The platform lives in `os_sys_windows.rs` and `os_sys_unix.rs`, reached
//! through the `sys` module below, the shape `net/sys/` already follows so the
//! cross-compile gates can hold the line. A target that is neither has no thread
//! API here and says so at compile time.

use alloc::sync::Arc;
use core::ffi;
use core::sync::atomic::{AtomicBool, Ordering};
use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::exception::verbose;
use crate::host::{cpu_count, llc};
use crate::profile;
use crate::simd_dispatch::level_cap;
use crate::sync::Mutex;

/// What a spawned thread publishes for its joiner.
struct Shared<T> {
    /// Set **after** `outcome` is written, so a reader that observes it
    /// also observes the value. The one fact of "this body has ended".
    done: AtomicBool,
    /// The body's value; stays `None` when the body panicked, which is
    /// what makes a panic distinguishable from any value `T` can take.
    outcome: Mutex<Option<T>>,
}

/// A running thread and the channel it will publish into.
///
/// Dropping one without joining detaches the thread: it keeps running and
/// the platform reclaims it on its own. That is the same bargain
/// `std::thread::JoinHandle` offers, and the task table relies on it —
/// entries are dropped wholesale when a thread's registry is torn down.
pub struct JoinHandle<T> {
    thread: Option<sys::Thread>,
    shared: Arc<Shared<T>>,
}

/// The body panicked; there is no value to hand back.
///
/// `Debug` so a test can `expect` on the `Result` and read what it got —
/// the same courtesy `std::thread::Result` extends.
#[derive(Debug)]
pub struct Panicked;

impl<T> JoinHandle<T> {
    /// `false` while the body is still running.
    ///
    /// A non-consuming peek: it reads the published flag rather than
    /// asking the OS, so it is a load and never a syscall.
    pub fn is_finished(&self) -> bool {
        self.shared.done.load(Ordering::Acquire)
    }

    /// Wait for the body and take its value.
    ///
    /// The platform wait is what orders the body's writes before this
    /// read; the flag is for [`Self::is_finished`], not for this. `Err`
    /// when the body panicked — the value was never published.
    pub fn join(mut self) -> Result<T, Panicked> {
        if let Some(t) = self.thread.take() {
            t.join();
        }
        self.shared.outcome.lock().take().ok_or(Panicked)
    }
}

impl<T> Drop for JoinHandle<T> {
    fn drop(&mut self) {
        // Not joined: hand the thread to the platform to reclaim. Without
        // this the handle leaks on Windows, and the thread's own stack and
        // bookkeeping leak on unix.
        if let Some(t) = self.thread.take() {
            t.detach();
        }
    }
}

/// Run `body` on a new OS thread, answering a handle to its value.
///
/// `name` is what a debugger and a profiler show for the thread; an empty
/// name leaves the platform default. `None` when the platform refused to
/// create the thread; what that costs is the caller's to decide.
pub fn spawn<T, F>(name: &str, body: F) -> Option<JoinHandle<T>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    spawn_then(name, body, || {})
}

/// [`spawn`], running `on_end` on the new thread as its last step.
///
/// The hook runs after the body's end is published — [`JoinHandle::is_finished`]
/// already answers `true` — and after a body that panicked too. A caller testing
/// `is_finished` under the hook's lock therefore never misses the end.
pub(crate) fn spawn_then<T, F, E>(name: &str, body: F, on_end: E) -> Option<JoinHandle<T>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    E: FnOnce() + Send + 'static,
{
    // Every environment read is forced (and cached) before a second thread
    // exists: `getenv` returns a pointer a concurrent `setenv` may free, and no
    // lock on this side can close that.
    verbose::prime();
    llc::prime();
    profile::prime();
    cpu_count::prime();
    level_cap::prime();

    let shared = Arc::new(Shared {
        done: AtomicBool::new(false),
        outcome: Mutex::new(None),
    });
    let payload: Box<dyn Runnable> = Box::new(Payload {
        name: name.to_string(),
        body,
        on_end,
        shared: shared.clone(),
    });

    // Erased to one concrete entry point, so the platform side has a
    // single `extern` signature to name whatever `T` and `F` are.
    let raw = Box::into_raw(Box::new(payload)).cast::<ffi::c_void>();
    match sys::create(raw) {
        Some(thread) => Some(JoinHandle {
            thread: Some(thread),
            shared,
        }),
        None => {
            // The thread never started, so nothing else can own this.
            // SAFETY: `raw` came from `Box::into_raw` above and no thread
            // observed it.
            drop(unsafe { Box::from_raw(raw.cast::<Box<dyn Runnable>>()) });
            None
        }
    }
}

/// The type-erased body a spawned thread runs.
trait Runnable: Send {
    fn run(self: Box<Self>);
}

struct Payload<T, F, E> {
    name: String,
    body: F,
    on_end: E,
    shared: Arc<Shared<T>>,
}

impl<T, F, E> Runnable for Payload<T, F, E>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    E: FnOnce() + Send + 'static,
{
    fn run(self: Box<Self>) {
        let Payload {
            name,
            body,
            on_end,
            shared,
        } = *self;

        // A Rust panic must not unwind past the platform's entry point:
        // unwinding across an `extern` boundary is undefined, and the
        // thread would take the process with it. Caught here, the missing
        // outcome is what tells the joiner the body panicked. The naming call
        // runs inside the same closure as the body for the same reason.
        let named_body = || {
            if !name.is_empty() {
                sys::set_current_name(&name);
            }
            body()
        };

        if let Ok(value) = catch_unwind(AssertUnwindSafe(named_body)) {
            *shared.outcome.lock() = Some(value);
        }
        // After the outcome, so a reader that sees the flag sees the value.
        shared.done.store(true, Ordering::Release);
        // The same boundary as the body's: a hook that panicked has no joiner to
        // report to, and its unwind must not leave the thread.
        drop(catch_unwind(AssertUnwindSafe(on_end)));
    }
}

/// The one entry point the platform calls, whatever the body's type.
///
/// # Safety
/// `raw` is the `Box<Box<dyn Runnable>>` [`spawn_then`] leaked, handed over
/// exactly once.
unsafe fn run_erased(raw: *mut ffi::c_void) {
    // SAFETY: the caller passes back the pointer `spawn_then` leaked, and the
    // platform calls this once per thread.
    let boxed = unsafe { Box::from_raw(raw.cast::<Box<dyn Runnable>>()) };
    (*boxed).run();
}

/// Stack bytes every spawned thread gets.
///
/// Explicit, and equal to what `std::thread` hands a thread it creates:
/// the platform defaults disagree (the executable's own on Windows, a far
/// larger one on Linux), so leaving it to them would make a recursion
/// depth that fits on one target overflow on another — a difference no
/// Axle program asked for.
const STACK_BYTES: usize = 2 * 1024 * 1024;

// ── Platform seam ───────────────────────────────────────────────────────
// Everything above is OS-agnostic. The modules below are the only place a
// thread API is named, and every target this runtime builds for reaches
// exactly one of them.

#[cfg(windows)]
#[path = "os_sys_windows.rs"]
mod sys;

#[cfg(unix)]
#[path = "os_sys_unix.rs"]
mod sys;

// A target with neither API reaches this, and the message names the seam
// to widen rather than leaving a link-time mystery. Threads are not
// optional here: `spawn` is what `axle_thread_spawn` and the offload pool
// are built on.
#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime: os_thread has no thread API for this target — add a `sys` \
     block beside the windows and unix ones"
);

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::{hint, panic};

    use super::*;

    #[test]
    fn test_a_body_value_reaches_its_joiner() {
        let h = spawn("axle-test", || 6 * 7).expect("the platform creates a thread");
        assert!(matches!(h.join(), Ok(42)));
    }

    #[test]
    fn test_a_finished_body_reports_finished() {
        let h = spawn("", || 1i64).expect("the platform creates a thread");
        // Joining is what makes this deterministic rather than a sleep:
        // the flag is published before the joiner can return.
        let shared = h.shared.clone();
        assert!(matches!(h.join(), Ok(1)));
        assert!(shared.done.load(Ordering::Acquire));
    }

    #[test]
    fn test_a_running_body_does_not_report_finished() {
        let (tx, rx) = mpsc::channel::<()>();
        let h = spawn("", move || {
            // Held open until the assertion below has run.
            let _ = rx.recv();
            7i64
        })
        .expect("the platform creates a thread");
        assert!(!h.is_finished(), "a body still waiting is not finished");
        tx.send(()).expect("the body is still receiving");
        assert!(matches!(h.join(), Ok(7)));
    }

    #[test]
    fn test_a_panicking_body_is_a_failure_and_not_a_value() {
        // The distinction the runtime needs: a panic must not be
        // indistinguishable from a returned `0`.
        let previous = panic::take_hook();
        panic::set_hook(Box::new(|_| {}));
        let h = spawn("", || -> i64 { panic!("the body gives up") })
            .expect("the platform creates a thread");
        let outcome = h.join();
        panic::set_hook(previous);
        assert!(outcome.is_err(), "a panicked body publishes no value");
    }

    #[test]
    fn test_a_panicking_body_still_reports_finished() {
        // The liveness peek must not hang on a body that gave up.
        let previous = panic::take_hook();
        panic::set_hook(Box::new(|_| {}));
        let h = spawn("", || -> i64 { panic!("the body gives up") })
            .expect("the platform creates a thread");
        let shared = h.shared.clone();
        let _ = h.join();
        panic::set_hook(previous);
        assert!(shared.done.load(Ordering::Acquire));
    }

    #[test]
    fn test_many_threads_each_carry_their_own_value() {
        let handles: Vec<_> = (0..16)
            .map(|i| spawn("", move || i * 2).expect("the platform creates a thread"))
            .collect();
        let values: Vec<i64> = handles
            .into_iter()
            .map(|h| h.join().unwrap_or(-1))
            .collect();
        assert_eq!(values, (0..16).map(|i| i * 2).collect::<Vec<i64>>());
    }

    #[test]
    fn test_dropping_a_handle_without_joining_leaves_the_body_running() {
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        let (tx, rx) = mpsc::channel::<()>();
        let h = spawn("", move || {
            flag.store(true, Ordering::Release);
            tx.send(()).ok();
        })
        .expect("the platform creates a thread");
        drop(h);
        rx.recv()
            .expect("the detached body still runs to completion");
        assert!(done.load(Ordering::Acquire));
    }

    #[test]
    fn test_a_detached_body_still_publishes_into_a_live_channel() {
        // Detaching must not leave the outcome channel dangling — the
        // `Arc` is what keeps it alive for the body alone.
        let h = spawn("", || 3i64).expect("the platform creates a thread");
        let shared = h.shared.clone();
        drop(h);
        while !shared.done.load(Ordering::Acquire) {
            hint::spin_loop();
        }
        assert_eq!(*shared.outcome.lock(), Some(3));
    }

    /// The hook runs with the end already published, which is what lets a caller
    /// test `is_finished` under its own lock and still be on the list the hook
    /// drains.
    #[test]
    fn test_the_end_hook_runs_after_the_end_is_published() {
        let (report, seen) = mpsc::channel::<()>();
        let h = spawn_then(
            "",
            || 9i64,
            move || {
                report.send(()).expect("the test is still receiving");
            },
        )
        .expect("the platform creates a thread");
        seen.recv().expect("the hook always runs");
        assert!(h.is_finished(), "the hook ran before the end was published");
        assert!(matches!(h.join(), Ok(9)));
    }

    /// A body that panicked still owes its end: a waiter registered on the hook
    /// would otherwise wait for a thread that is gone.
    #[test]
    fn test_the_end_hook_runs_after_a_panicking_body() {
        let (report, seen) = mpsc::channel::<()>();
        let previous = panic::take_hook();
        panic::set_hook(Box::new(|_| {}));
        let h = spawn_then(
            "",
            || -> i64 { panic!("the body gives up") },
            move || {
                report.send(()).expect("the test is still receiving");
            },
        )
        .expect("the platform creates a thread");
        let ran = seen.recv().is_ok();
        let outcome = h.join();
        panic::set_hook(previous);
        assert!(ran, "the hook did not run after a panic");
        assert!(outcome.is_err());
    }

    #[test]
    fn test_a_body_gets_the_stack_it_was_promised() {
        /// Stack to consume: above the 1 MiB a Windows executable hands a thread
        /// by default, below the `STACK_BYTES` the thread was promised.
        const STACK_TO_USE: usize = STACK_BYTES / 4 * 3;

        // The depth is measured as the distance between the address of a local in
        // the first frame and in the current one, so it holds whatever size a
        // frame takes in this build profile. The `max` after the call keeps the
        // recursion from being a tail call.
        fn descend(base: usize) -> usize {
            let marker = core::hint::black_box(0u8);
            let used = base.abs_diff(core::ptr::addr_of!(marker) as usize);
            match used >= STACK_TO_USE {
                true => used,
                false => descend(base).max(used),
            }
        }
        let h = spawn("", || {
            let marker = core::hint::black_box(0u8);
            descend(core::ptr::addr_of!(marker) as usize)
        })
        .expect("the platform creates a thread");
        let used = h.join().expect("the promised stack was not there");
        assert!(used >= STACK_TO_USE);
    }
}

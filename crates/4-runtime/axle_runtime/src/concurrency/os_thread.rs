//! OS threads — the single seam between this runtime and the platform's
//! thread API.
//!
//! `std::thread::spawn` is not used in production code, and that is the
//! whole reason this module exists. It registers a thread-local **with a
//! destructor** (`std::thread::spawnhook::ChildSpawnHooks`), and a
//! thread-local that must be dropped makes the compiler emit a TLS
//! teardown callback the PE's TLS directory references — a linker root
//! `/OPT:REF` cannot discard, reaching std's panic hook, the backtrace
//! printer and the symbol demangler. A `staticlib` fuses its codegen
//! units into one object, so naming `std::thread::spawn` anywhere in this
//! crate puts all of that in *every* binary the compiler produces,
//! including one whose `main` is `return 0`. The measurement is in
//! `.claude/roadmap/perf.md` §6.9. Test code may still name it: `#[cfg(test)]`
//! items are not in the shipped archive.
//!
//! What is reproduced here is exactly what the runtime used of
//! `JoinHandle` and no more: run a closure on a new thread, publish its
//! value, let one joiner take it, tell a caller whether it has finished,
//! and report a body that panicked as a failure rather than a value.
//!
//! **The platform lives in the `cfg` blocks at the bottom** and nowhere
//! else — the shape `net/async_io_sys.rs` and the poller's raw-handle trio
//! already follow, so the cross-compile gates can hold the line. A target
//! that is neither Windows nor unix has no thread API here and says so at
//! compile time rather than losing its threads silently.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::exception::verbose;
use crate::host::llc;
use crate::profile;
use crate::sync::Mutex;

/// What a spawned thread publishes for its joiner.
struct Shared<T> {
    /// Set **after** `outcome` is written, so a reader that observes it
    /// also observes the value.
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
pub(crate) struct JoinHandle<T> {
    thread: Option<sys::Thread>,
    shared: Arc<Shared<T>>,
}

/// The body panicked; there is no value to hand back.
///
/// `Debug` so a test can `expect` on the `Result` and read what it got —
/// the same courtesy `std::thread::Result` extends.
#[derive(Debug)]
pub(crate) struct Panicked;

impl<T> JoinHandle<T> {
    /// `false` while the body is still running.
    ///
    /// A non-consuming peek: it reads the published flag rather than
    /// asking the OS, so it is a load and never a syscall.
    pub(crate) fn is_finished(&self) -> bool {
        self.shared.done.load(Ordering::Acquire)
    }

    /// Wait for the body and take its value.
    ///
    /// The platform wait is what orders the body's writes before this
    /// read; the flag is for [`Self::is_finished`], not for this. `Err`
    /// when the body panicked — the value was never published.
    pub(crate) fn join(mut self) -> Result<T, Panicked> {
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
/// create the thread, which every caller here treats as fatal rather than
/// silently running with fewer workers than it promised.
pub(crate) fn spawn<T, F>(name: &str, body: F) -> Option<JoinHandle<T>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    // Every environment read this runtime performs is forced here, on the
    // thread that is about to create another one and therefore while this is
    // still the only one. `getenv` and the unix `environ` walk hand back a
    // borrowed pointer into a table that a concurrent `setenv` is free to
    // free and reallocate — a use-after-free no lock on this side can close,
    // because the writer is `libc`'s and takes none. Reading before a second
    // thread exists removes the concurrency instead of guarding it, and both
    // readers cache, so nothing queries the environment afterwards.
    verbose::prime();
    llc::prime();
    profile::prime();

    let shared = Arc::new(Shared {
        done: AtomicBool::new(false),
        outcome: Mutex::new(None),
    });
    let payload: Box<dyn Runnable> = Box::new(Payload {
        name: name.to_string(),
        body,
        shared: shared.clone(),
    });
    // Erased to one concrete entry point, so the platform side has a
    // single `extern` signature to name whatever `T` and `F` are.
    let raw = Box::into_raw(Box::new(payload)).cast::<std::ffi::c_void>();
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

struct Payload<T, F> {
    name: String,
    body: F,
    shared: Arc<Shared<T>>,
}

impl<T, F> Runnable for Payload<T, F>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    fn run(self: Box<Self>) {
        let Payload { name, body, shared } = *self;
        if !name.is_empty() {
            sys::set_current_name(&name);
        }
        // A Rust panic must not unwind past the platform's entry point:
        // unwinding across an `extern` boundary is undefined, and the
        // thread would take the process with it. Caught here, the missing
        // outcome is what tells the joiner the body panicked.
        if let Ok(value) = catch_unwind(AssertUnwindSafe(body)) {
            *shared.outcome.lock() = Some(value);
        }
        // After the outcome, so a reader that sees the flag sees the value.
        shared.done.store(true, Ordering::Release);
    }
}

/// The one entry point the platform calls, whatever the body's type.
///
/// # Safety
/// `raw` is the `Box<Box<dyn Runnable>>` [`spawn`] leaked, handed over
/// exactly once.
unsafe fn run_erased(raw: *mut std::ffi::c_void) {
    // SAFETY: the caller passes back the pointer `spawn` leaked, and the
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
// Everything above is OS-agnostic. The blocks below are the only place a
// thread API is named, and every target this runtime builds for reaches
// exactly one of them.

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;

    // kernel32, already on every Axle program's link line. Declared here
    // rather than taken from a crate, so the seam has no dependency of its
    // own to keep in step.
    extern "system" {
        fn CreateThread(
            attrs: *mut c_void,
            stack_bytes: usize,
            start: unsafe extern "system" fn(*mut c_void) -> u32,
            param: *mut c_void,
            flags: u32,
            thread_id: *mut u32,
        ) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, millis: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetCurrentThread() -> *mut c_void;
        fn GetModuleHandleA(name: *const u8) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }

    /// `WaitForSingleObject` with no deadline.
    const INFINITE: u32 = u32::MAX;

    /// Makes `CreateThread` read `dwStackSize` as the **reserve**.
    ///
    /// Without it the argument is the initial *commit*, so every thread
    /// would charge [`super::STACK_BYTES`] of pagefile the moment it
    /// starts instead of faulting pages in as the stack grows. `std`
    /// passes this flag, which is what makes the size promised above the
    /// same promise on both platforms rather than the same number.
    const STACK_SIZE_PARAM_IS_A_RESERVATION: u32 = 0x0001_0000;

    /// A live thread's handle. Closed by `join` or `detach`, never twice.
    pub(super) struct Thread(*mut c_void);

    // SAFETY: a Windows thread handle is a process-wide kernel object; the
    // runtime moves one to whichever thread joins it, and only ever one.
    unsafe impl Send for Thread {}

    pub(super) fn create(payload: *mut c_void) -> Option<Thread> {
        // SAFETY: `entry` matches the signature `CreateThread` expects and
        // `payload` is the pointer it hands straight back to it.
        let handle = unsafe {
            CreateThread(
                std::ptr::null_mut(),
                super::STACK_BYTES,
                entry,
                payload,
                STACK_SIZE_PARAM_IS_A_RESERVATION,
                std::ptr::null_mut(),
            )
        };
        (!handle.is_null()).then_some(Thread(handle))
    }

    unsafe extern "system" fn entry(param: *mut c_void) -> u32 {
        // SAFETY: `param` is the pointer `create` was given, once.
        unsafe { super::run_erased(param) };
        0
    }

    impl Thread {
        pub(super) fn join(self) {
            // SAFETY: `self.0` is a live handle this owns; the wait
            // returns once the thread has finished.
            unsafe {
                WaitForSingleObject(self.0, INFINITE);
                CloseHandle(self.0);
            }
        }

        pub(super) fn detach(self) {
            // Closing the handle does not stop the thread — it drops this
            // side's reference and lets the kernel reclaim it at exit.
            // SAFETY: `self.0` is a live handle this owns.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// `SetThreadDescription`, looked up at run time rather than imported.
    ///
    /// It arrived in Windows 10 1607, and the import libraries do not all
    /// carry it — a `windows-gnu` toolchain older than the entry point
    /// would fail to *link* a binary over a thread's display name. Looked
    /// up, an older host or a thinner toolchain simply leaves threads
    /// unnamed, which is a debugger's inconvenience and never a
    /// correctness question.
    type SetThreadDescriptionFn = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;

    fn set_thread_description() -> Option<SetThreadDescriptionFn> {
        // SAFETY: both names are NUL-terminated literals, and the returned
        // address — when non-null — is the documented entry point, whose
        // signature is transcribed above.
        unsafe {
            let module = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
            if module.is_null() {
                return None;
            }
            let proc = GetProcAddress(module, c"SetThreadDescription".as_ptr().cast());
            (!proc.is_null())
                .then(|| std::mem::transmute::<*mut c_void, SetThreadDescriptionFn>(proc))
        }
    }

    pub(super) fn set_current_name(name: &str) {
        let Some(set_name) = set_thread_description() else {
            return;
        };
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call. A failure
        // is ignored: a thread without a name is a debugging inconvenience,
        // never a correctness question.
        unsafe { set_name(GetCurrentThread(), wide.as_ptr()) };
    }
}

#[cfg(unix)]
mod sys {
    use std::ffi::c_void;

    /// A live thread's id. Joined or detached exactly once.
    pub(super) struct Thread(libc::pthread_t);

    // SAFETY: a `pthread_t` may be joined from any thread, and the runtime
    // moves one to whichever thread joins it — only ever one.
    unsafe impl Send for Thread {}

    pub(super) fn create(payload: *mut c_void) -> Option<Thread> {
        // SAFETY: `pthread_attr_t` is a plain C struct for which all-zero
        // bytes are a valid (if meaningless) value; nothing reads it before
        // `pthread_attr_init` below fills it in.
        let mut attr: libc::pthread_attr_t = unsafe { std::mem::zeroed() };
        // SAFETY: `attr` is a fresh value this owns for the whole call;
        // every entry point below is documented to take an initialised one.
        unsafe {
            if libc::pthread_attr_init(&mut attr) != 0 {
                return None;
            }
            // A refusal here is not fatal: the size is a promise about
            // recursion depth, and a thread on the platform default still
            // runs. Refusing to create it would turn a smaller stack into
            // no thread at all, which is the worse of the two.
            let _ = libc::pthread_attr_setstacksize(&mut attr, super::STACK_BYTES);
        }
        let mut tid: libc::pthread_t = 0;
        // SAFETY: `entry` matches the signature `pthread_create` expects
        // and `payload` is the pointer it hands straight back to it.
        let rc = unsafe { libc::pthread_create(&mut tid, &attr, entry, payload) };
        // SAFETY: `attr` was initialised above and is not used again.
        unsafe { libc::pthread_attr_destroy(&mut attr) };
        (rc == 0).then_some(Thread(tid))
    }

    /// `pthread_create` takes a **safe** `extern "C"` pointer, so this is
    /// not `unsafe fn`: the obligation is discharged inside the body, on
    /// the one argument the platform hands straight back from `create`.
    extern "C" fn entry(param: *mut c_void) -> *mut c_void {
        // SAFETY: `param` is the pointer `create` was given, once.
        unsafe { super::run_erased(param) };
        std::ptr::null_mut()
    }

    impl Thread {
        pub(super) fn join(self) {
            // SAFETY: `self.0` was created here and is joined once.
            unsafe { libc::pthread_join(self.0, std::ptr::null_mut()) };
        }

        pub(super) fn detach(self) {
            // SAFETY: as in `join` — detaching instead hands the thread's
            // own bookkeeping to the platform to reclaim when it ends.
            unsafe { libc::pthread_detach(self.0) };
        }
    }

    pub(super) fn set_current_name(name: &str) {
        // Linux caps the name at 16 bytes including the NUL and rejects a
        // longer one outright rather than truncating, so truncate here.
        let mut bytes: Vec<u8> = name.bytes().take(15).collect();
        bytes.push(0);
        // SAFETY: `bytes` is NUL-terminated and outlives the call. A
        // failure is ignored — a thread without a name is a debugging
        // inconvenience, never a correctness question.
        #[cfg(target_os = "linux")]
        unsafe {
            libc::pthread_setname_np(libc::pthread_self(), bytes.as_ptr().cast())
        };
        // macOS names the *calling* thread and takes no id, which is why
        // this runs from inside the body rather than from the spawner.
        #[cfg(target_os = "macos")]
        unsafe {
            libc::pthread_setname_np(bytes.as_ptr().cast())
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = bytes;
    }
}

// A target with neither API reaches this, and the message names the seam
// to widen rather than leaving a link-time mystery. Threads are not
// optional here: `spawn` is what `axle_thread_spawn` and the offload pool
// are built on.
#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime: os_thread has no thread API for this target —      add a `sys` block beside the windows and unix ones"
);

#[cfg(test)]
mod tests {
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
        let (tx, rx) = std::sync::mpsc::channel::<()>();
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
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let h = spawn("", || -> i64 { panic!("the body gives up") })
            .expect("the platform creates a thread");
        let outcome = h.join();
        std::panic::set_hook(previous);
        assert!(outcome.is_err(), "a panicked body publishes no value");
    }

    #[test]
    fn test_a_panicking_body_still_reports_finished() {
        // The liveness peek must not hang on a body that gave up.
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let h = spawn("", || -> i64 { panic!("the body gives up") })
            .expect("the platform creates a thread");
        let shared = h.shared.clone();
        let _ = h.join();
        std::panic::set_hook(previous);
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
        let (tx, rx) = std::sync::mpsc::channel::<()>();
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
            std::hint::spin_loop();
        }
        assert_eq!(*shared.outcome.lock(), Some(3));
    }

    #[test]
    fn test_a_body_gets_the_stack_it_was_promised() {
        // A recursion that fits comfortably inside `STACK_BYTES` and would
        // not inside a small platform default. Recursive rather than a big
        // local so the optimiser cannot fold the frames away.
        fn deep(n: u32, acc: u64) -> u64 {
            let pad = [n as u64; 64];
            if n == 0 {
                return acc + pad[0];
            }
            deep(n - 1, acc.wrapping_add(pad[63]))
        }
        let h = spawn("", || deep(1200, 0)).expect("the platform creates a thread");
        assert!(h.join().is_ok(), "the promised stack was not there");
    }
}

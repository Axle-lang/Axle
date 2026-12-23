//! `std/sys/process` — the child-process half: `ProcessBuilder` and
//! `Process`.
//!
//! Pairs with the two classes in `axle/sys/process.axle`; the free functions
//! of the same module — argv, cwd, env, this process's own identity — are
//! `native/sys/process.rs`. The split is the subject: everything here is
//! about a process this one *started*.
//!
//! `ProcessBuilder` accumulates command, argv, environment and working
//! directory. The shims here only edit it; the chain is the Axle setters'
//! `return self`, so `pb.addArg(a).addArg(b)` reads as one expression and the
//! build exports each setter as handing its receiver back. `start()` hands that
//! configuration to [`spawn`] and registers a fresh `Process` bound to the
//! child.
//!
//! Entry: an `i64` handle plus marshalled strings. Exit: every shim is total
//! — a failure is an `AxleException` raised into the thread-local slot plus a
//! sentinel return (`0` for a handle, `-1` for a status), never a panic,
//! which at a C-ABI boundary would be undefined behaviour.

use core::mem;
use std::sync::Arc;

use axle_common::lang::exception_name as exception_class_name;

use axle_runtime::blocker::BlockingCall;
use axle_runtime::coro;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_runtime::sync::Mutex;
use axle_runtime::wait::{Poll, TaskLatch};
use axle_stdlib_macros::axle_native;

use crate::native::handles;
use crate::native::net::blocking;

mod spawn;

use spawn::{Captured, Child, Killer, SpawnPlan, Stdio, NO_STATUS};

/// What a `ProcessBuilder` has accumulated so far.
///
/// Registered behind the handle table's `Mutex`, so a chain method reaches it
/// through [`handles::with_mut`] and never holds a lock across a spawn.
pub struct ProcessBuilderState {
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: Vec<(String, String)>,
    stdio: Stdio,
}

/// A spawned child, what it has written, and the status it ended with.
///
/// `child` becomes `None` once the child has been waited for: the exit status
/// is kept separately because `exitValue()` must keep answering long after
/// the process itself is gone.
///
/// While a `waitFor` is in progress the child is out of this state, on the
/// worker that waits for it — `waiting` says so, and `pid` keeps the answer
/// the child would give. `killer` is what stays: it ends the process from
/// here whoever holds the child, and `exited` is what a second `waitFor`
/// waits on until the first has recorded the status.
pub struct ProcessState {
    child: Option<Child>,
    killer: Killer,
    exited: Arc<TaskLatch>,
    output: Captured,
    exit_code: Option<i32>,
    pid: i64,
    waiting: Waiting,
}

/// Whether a `waitFor` has the child on a worker right now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Waiting {
    /// The child, if any, is in the state.
    Idle,
    /// A worker holds the child and is waiting for it to exit.
    OnWorker,
}

/// What a `Process` handle registers: shared, so a `waitFor` parked while the
/// worker waits holds the state rather than a borrow of the handle the owner's
/// scope may release meanwhile.
type SharedProcess = Arc<Mutex<ProcessState>>;

/// The `-1` the `Process` surface documents for "no status yet, or none this
/// ABI can express".
const NO_PID: i64 = NO_STATUS as i64;

/// Run `f` on the process state behind `handle`, or answer `default` for the
/// null handle.
fn with_process<R>(handle: i64, default: R, f: impl FnOnce(&mut ProcessState) -> R) -> R {
    handles::with_or_default::<SharedProcess, R>(handle, default, |process| f(&mut process.lock()))
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder_new(command: AxleString) -> i64 {
    handles::register_locked(ProcessBuilderState {
        command: command.as_str().to_string(),
        args: Vec::new(),
        cwd: None,
        env: Vec::new(),
        // Capturing is the default the class documents; `inheritIO()` is what
        // opts out of it.
        stdio: Stdio::Capture,
    })
}

/// Apply `edit` to the builder behind `handle`. The chain itself is the Axle
/// setter's `return self`, so the shim answers nothing: a handle it handed back
/// would read, to a consumer of the bodiless native, as a fresh one. A dead
/// handle is a silent no-op; `start()` is where the invalid handle is
/// reported, once.
fn edit_builder(handle: i64, edit: impl FnOnce(&mut ProcessBuilderState)) {
    handles::with_mut::<ProcessBuilderState, ()>(handle, edit);
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder___addArg(handle: i64, arg: AxleString) {
    edit_builder(handle, |state| state.args.push(arg.as_str().to_string()))
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder___setDirectory(handle: i64, dir: AxleString) {
    edit_builder(handle, |state| state.cwd = Some(dir.as_str().to_string()))
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder___setEnv(handle: i64, key: AxleString, value: AxleString) {
    edit_builder(handle, |state| {
        state
            .env
            .push((key.as_str().to_string(), value.as_str().to_string()))
    })
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder___inheritIO(handle: i64) {
    edit_builder(handle, |state| state.stdio = Stdio::Inherit)
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder_start(handle: i64, _err: *mut AxleException) -> i64 {
    // `_err` is the codegen-omitted placeholder; propagation flows through
    // `AxleException::raise` → `axle_native_throw`, and the `0` returned on
    // every failure path is never observed by a sema-clean caller because the
    // throw short-circuits the use.
    let outcome =
        handles::with_mut::<ProcessBuilderState, Result<Child, String>>(handle, |state| {
            spawn::spawn(&SpawnPlan {
                command: &state.command,
                args: &state.args,
                cwd: state.cwd.as_deref(),
                env: &state.env,
                stdio: state.stdio,
            })
            .map_err(|refusal| {
                format!(
                    "ProcessBuilder.start(): failed to spawn '{}': {}",
                    state.command, refusal
                )
            })
        });
    match outcome {
        Some(Ok(child)) => register_process(child),
        Some(Err(message)) => {
            AxleException::raise(exception_class_name::IO_EXCEPTION, &message);
            0
        }
        None => {
            AxleException::raise(
                exception_class_name::IO_EXCEPTION,
                "ProcessBuilder.start(): invalid ProcessBuilder handle",
            );
            0
        }
    }
}

/// Register a freshly started `child` as a `Process` handle.
fn register_process(child: Child) -> i64 {
    let state = ProcessState {
        pid: child.id(),
        killer: child.killer(),
        exited: Arc::new(TaskLatch::new(1)),
        child: Some(child),
        output: Captured::default(),
        exit_code: None,
        waiting: Waiting::Idle,
    };
    handles::register::<SharedProcess>(Arc::new(Mutex::new(state)))
}

#[axle_native]
fn __axle_stdlib_process_Process_new() -> i64 {
    // Sentinel; a real `Process` only ever comes from `ProcessBuilder.start()`.
    0
}

/// The wait for the child to exit, and the status it ended with.
///
/// The child moves to the worker with the capture so far. The state's lock is
/// never held across the wait, so a sibling's `isAlive` or `exitValue` answers
/// meanwhile, and a `destroy` ends the process through the state's [`Killer`],
/// which the worker does not hold.
///
/// The worker records the status itself, so whoever else waits on `exited` is
/// answered even when the frame that took the child gave its own wait up.
fn waiting_for_exit(
    taken: TakenChild,
) -> BlockingCall<impl FnOnce() -> i32 + Send + 'static, impl FnOnce(Option<i32>) -> i32> {
    blocking::call_or(move || taken.wait(), NO_STATUS)
}

/// The child a `waitFor` took out of its process, to be waited for on a worker.
/// Dropping it, waited for or not, opens the process's latch: a second `waitFor`
/// is parked on it, and one left waiting for a status that never comes would
/// never return.
struct TakenChild {
    process: SharedProcess,
    child: Child,
    output: Captured,
}

impl TakenChild {
    /// Take the child out of `process`, `None` when another wait has it or had
    /// it.
    fn of(process: &SharedProcess) -> Option<Self> {
        let mut state = process.lock();
        let child = state.child.take()?;
        state.waiting = Waiting::OnWorker;
        Some(Self {
            process: Arc::clone(process),
            child,
            output: mem::take(&mut state.output),
        })
    }

    /// Wait for the exit, then record the status and what the child wrote.
    fn wait(mut self) -> i32 {
        let code = self.child.wait(&mut self.output);
        let mut state = self.process.lock();
        state.output = mem::take(&mut self.output);
        state.exit_code = Some(code);
        code
    }
}

impl Drop for TakenChild {
    fn drop(&mut self) {
        let exited = {
            let mut state = self.process.lock();
            state.waiting = Waiting::Idle;
            Arc::clone(&state.exited)
        };
        exited.count_down();
    }
}

/// Wait for the child to exit and answer its status.
///
/// A second `waitFor` while the first is parked waits for the first to record
/// the status and answers it; after the exit it answers at once.
#[axle_native]
fn __axle_stdlib_process_Process_waitFor(handle: i64) -> i32 {
    let Some(process) = share_of(handle) else {
        return NO_STATUS;
    };
    match TakenChild::of(&process) {
        Some(taken) => waiting_for_exit(taken).wait(),
        None => {
            let exited = Arc::clone(&process.lock().exited);
            // The latch is never closed, so the wait ends only by opening.
            let _opened = exited.wait();
            recorded_status(&process)
        }
    }
}

/// `waitFor`'s suspend form.
#[axle_native]
fn __axle_stdlib_process_Process___pollWaitFor(handle: i64) -> i64 {
    let Some(process) = share_of(handle) else {
        return coro::register_ready(i64::from(NO_STATUS));
    };
    match TakenChild::of(&process) {
        Some(taken) => waiting_for_exit(taken).future(),
        None => {
            let exited = Arc::clone(&process.lock().exited);
            coro::register_wait(move || match exited.poll_wait() {
                Poll::Pending => None,
                Poll::Ready(_opened) => Some(i64::from(recorded_status(&process))),
            })
        }
    }
}

/// A share of the process behind `handle`, `None` for the null handle.
fn share_of(handle: i64) -> Option<SharedProcess> {
    handles::with::<SharedProcess, SharedProcess>(handle, Arc::clone)
}

/// The status the wait that took the child recorded.
fn recorded_status(process: &SharedProcess) -> i32 {
    process.lock().exit_code.unwrap_or(NO_STATUS)
}

#[axle_native]
fn __axle_stdlib_process_Process_exitValue(handle: i64) -> i32 {
    with_process(handle, NO_STATUS, |state| {
        state.exit_code.unwrap_or(NO_STATUS)
    })
}

#[axle_native]
fn __axle_stdlib_process_Process_isAlive(handle: i64) -> bool {
    with_process(handle, false, |state| {
        state.waiting == Waiting::OnWorker
            || state
                .child
                .as_mut()
                .map(|child| child.is_running())
                .unwrap_or(false)
    })
}

#[axle_native]
fn __axle_stdlib_process_Process_destroy(handle: i64) {
    with_process(handle, (), |state| {
        if state.exit_code.is_none() {
            state.killer.kill();
        }
    })
}

#[axle_native]
fn __axle_stdlib_process_Process_pid(handle: i64) -> i64 {
    with_process(handle, NO_PID, |state| {
        let live = state.child.is_some() || state.waiting == Waiting::OnWorker;
        if live {
            state.pid
        } else {
            NO_PID
        }
    })
}

#[axle_native]
fn __axle_stdlib_process_Process_getStdout(handle: i64, _err: *mut AxleException) -> AxleString {
    captured_text(handle, |captured| &captured.stdout)
}

#[axle_native]
fn __axle_stdlib_process_Process_getStderr(handle: i64, _err: *mut AxleException) -> AxleString {
    captured_text(handle, |captured| &captured.stderr)
}

/// One captured stream, rendered for Axle source.
///
/// Lossy, and deliberately: a child's output is whatever bytes it wrote, and
/// an Axle `string` is UTF-8 — refusing to answer because a byte was not
/// would leave the caller with nothing at all for output that is otherwise
/// readable.
///
/// A NUL is substituted like any other byte an Axle `string` cannot carry:
/// `AxleString` is NUL-terminated for the C boundary. This keeps the accessors
/// non-throwing, as their surface declares.
fn captured_text(handle: i64, pick: impl FnOnce(&Captured) -> &Vec<u8>) -> AxleString {
    let text = with_process(handle, String::new(), |state| {
        text_from_captured(pick(&state.output))
    });
    AxleString::from_rust(text)
}

/// Decode captured bytes as text, one `U+FFFD` per byte the source form cannot
/// carry: invalid UTF-8, and a NUL (which an `AxleString` cannot hold).
fn text_from_captured(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes).into_owned();
    if text.as_bytes().contains(&0) {
        return text.replace('\0', "\u{FFFD}");
    }
    text
}

#[axle_native]
fn __axle_stdlib_process_Process___release(handle: i64) {
    handles::release::<SharedProcess>(handle);
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder___release(handle: i64) {
    handles::release::<Mutex<ProcessBuilderState>>(handle);
}

#[cfg(test)]
mod tests {
    use std::{ptr, thread};

    use super::*;

    /// The shell of the host, and the flag that makes it run one command
    /// line.
    fn shell() -> (&'static str, &'static str) {
        #[cfg(windows)]
        {
            ("cmd", "/c")
        }
        #[cfg(unix)]
        {
            ("sh", "-c")
        }
    }

    fn axle(text: &str) -> AxleString {
        AxleString::from_rust(text.to_string())
    }

    /// A builder for `script`, run through the host shell.
    fn builder_for(script: &str) -> i64 {
        let (command, flag) = shell();
        let handle = __axle_stdlib_process_ProcessBuilder_new(axle(command));
        __axle_stdlib_process_ProcessBuilder___addArg(handle, axle(flag));
        __axle_stdlib_process_ProcessBuilder___addArg(handle, axle(script));
        handle
    }

    /// `start()` on a binary that is not there must return the `0` sentinel —
    /// not a handle pointing nowhere, which is what a caller would then use.
    #[test]
    fn test_process_builder_start_missing_binary_returns_zero_sentinel() {
        let builder = __axle_stdlib_process_ProcessBuilder_new(axle("__no_such_binary_xyz_axle__"));
        assert!(builder != 0, "a ProcessBuilder handle is never zero");
        let child = __axle_stdlib_process_ProcessBuilder_start(builder, ptr::null_mut());
        assert_eq!(
            child, 0,
            "start() on a missing binary must return 0, not a live handle"
        );
        handles::release::<Mutex<ProcessBuilderState>>(builder);
    }

    #[test]
    fn test_process_builder_start_on_an_invalid_handle_returns_zero_sentinel() {
        assert_eq!(
            __axle_stdlib_process_ProcessBuilder_start(0, ptr::null_mut()),
            0
        );
    }

    /// Two spawns from two threads, each waited on to completion.
    ///
    /// Inheritance is a property of the handle, not of the call: while one
    /// thread holds its child's stdout write end open — it must, until
    /// `CreateProcessW` has duplicated it — a spawn on another thread inherits
    /// it too. The pipe then has a writer after the first child exits, so its
    /// drain never reaches end of file and `waitFor` never returns, while
    /// holding that child's own lock so `isAlive` and `destroy` block behind
    /// it.
    ///
    /// A hang is what this catches, so the assertion is that both threads
    /// finish at all. `join` on a thread that never returns is a test that
    /// never returns — the bounded wait below turns that into a failure with a
    /// message instead of a run that has to be killed.
    #[test]
    fn test_two_concurrent_spawns_do_not_inherit_each_other_pipes() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let (tx, rx) = mpsc::channel();
        let mut threads = Vec::new();
        for i in 0..2 {
            let tx = tx.clone();
            threads.push(thread::spawn(move || {
                let builder = builder_for("exit 0");
                let child = __axle_stdlib_process_ProcessBuilder_start(builder, ptr::null_mut());
                let status = if child == 0 {
                    -1
                } else {
                    let s = __axle_stdlib_process_Process_waitFor(child);
                    handles::release::<SharedProcess>(child);
                    s
                };
                handles::release::<Mutex<ProcessBuilderState>>(builder);
                let _ = tx.send((i, status));
            }));
        }
        drop(tx);

        let deadline = Instant::now() + Duration::from_secs(60);
        let mut done = 0;
        while done < 2 {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "a concurrent spawn did not finish: one child is holding the other's pipe open"
            );
            match rx.recv_timeout(left) {
                Ok((_, status)) => {
                    assert_eq!(status, 0, "the host shell must exit 0");
                    done += 1;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("a concurrent spawn did not finish within the deadline")
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert_eq!(done, 2, "both spawns must complete");
        for t in threads {
            let _ = t.join();
        }
    }
    #[test]
    fn test_wait_for_reports_the_child_exit_status() {
        let builder = builder_for("exit 3");
        let child = __axle_stdlib_process_ProcessBuilder_start(builder, ptr::null_mut());
        assert!(child != 0, "the host shell must spawn");
        assert_eq!(__axle_stdlib_process_Process_waitFor(child), 3);
        assert_eq!(__axle_stdlib_process_Process_exitValue(child), 3);
        assert!(!__axle_stdlib_process_Process_isAlive(child));
        handles::release::<Mutex<ProcessBuilderState>>(builder);
        handles::release::<SharedProcess>(child);
    }

    /// A `waitFor` in progress leaves the process reachable: a sibling's
    /// `isAlive` answers at once, and answers that the child is still running.
    #[test]
    fn test_wait_for_leaves_the_process_reachable_while_the_child_runs() {
        use std::time::{Duration, Instant};

        #[cfg(windows)]
        let script = "ping -n 3 127.0.0.1 > nul";
        #[cfg(unix)]
        let script = "sleep 2";
        let builder = builder_for(script);
        let child = __axle_stdlib_process_ProcessBuilder_start(builder, ptr::null_mut());
        assert!(child != 0, "the host shell must spawn");
        let waiter = thread::spawn(move || __axle_stdlib_process_Process_waitFor(child));
        thread::sleep(Duration::from_millis(300));

        let asked = Instant::now();
        let alive = __axle_stdlib_process_Process_isAlive(child);
        let answered_in = asked.elapsed();
        assert!(alive, "the child is running while waitFor waits for it");
        assert!(
            answered_in < Duration::from_millis(1000),
            "isAlive waited {answered_in:?} behind the parked waitFor"
        );

        assert_eq!(waiter.join().expect("the waiting thread ends"), 0);
        handles::release::<Mutex<ProcessBuilderState>>(builder);
        handles::release::<SharedProcess>(child);
    }

    /// A builder for `program` run directly with `args`, no shell between: a
    /// shell is a parent the kill would reach while the program it started keeps
    /// the child's pipes open, and the wait would then outlast the kill.
    fn direct_builder(program: &str, args: &[&str]) -> i64 {
        let handle = __axle_stdlib_process_ProcessBuilder_new(axle(program));
        for arg in args {
            __axle_stdlib_process_ProcessBuilder___addArg(handle, axle(arg));
        }
        handle
    }

    /// A child that outlives every bound in these tests unless it is killed.
    fn long_running_builder() -> i64 {
        #[cfg(windows)]
        {
            direct_builder("ping", &["-n", "60", "127.0.0.1"])
        }
        #[cfg(unix)]
        {
            direct_builder("sleep", &["60"])
        }
    }

    /// A `destroy` from a sibling ends a child a `waitFor` is parked on: the
    /// wait returns long before the child would have ended on its own, with the
    /// status of a killed process rather than a success.
    #[test]
    fn test_destroy_during_wait_for_ends_the_child_within_a_bound() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        const BOUND: Duration = Duration::from_secs(20);

        let builder = long_running_builder();
        let child = __axle_stdlib_process_ProcessBuilder_start(builder, ptr::null_mut());
        assert!(child != 0, "the child must spawn");
        let (tx, rx) = mpsc::channel();
        let waiter = thread::spawn(move || {
            let _ = tx.send(__axle_stdlib_process_Process_waitFor(child));
        });
        thread::sleep(Duration::from_millis(300));

        let asked = Instant::now();
        __axle_stdlib_process_Process_destroy(child);
        let status = rx
            .recv_timeout(BOUND)
            .expect("destroy left the waitFor waiting for the whole life of the child");
        assert!(asked.elapsed() < BOUND);
        assert_ne!(status, 0, "a killed child does not exit cleanly");
        assert_eq!(__axle_stdlib_process_Process_exitValue(child), status);
        waiter.join().expect("the waiting thread ends");
        handles::release::<Mutex<ProcessBuilderState>>(builder);
        handles::release::<SharedProcess>(child);
    }

    /// Two `waitFor`s on one child, the second arriving while the first is
    /// parked, both answer the status the child ended with.
    #[test]
    fn test_two_concurrent_wait_for_calls_answer_the_same_status() {
        use std::sync::mpsc;
        use std::time::Duration;

        const BOUND: Duration = Duration::from_secs(30);

        #[cfg(windows)]
        let script = "ping -n 3 127.0.0.1 > nul & exit 7";
        #[cfg(unix)]
        let script = "sleep 1; exit 7";
        let builder = builder_for(script);
        let child = __axle_stdlib_process_ProcessBuilder_start(builder, ptr::null_mut());
        assert!(child != 0, "the host shell must spawn");
        let (tx, rx) = mpsc::channel();
        let mut waiters = Vec::new();
        for _ in 0..2 {
            let tx = tx.clone();
            waiters.push(thread::spawn(move || {
                let _ = tx.send(__axle_stdlib_process_Process_waitFor(child));
            }));
            thread::sleep(Duration::from_millis(300));
        }
        drop(tx);
        for _ in 0..2 {
            assert_eq!(
                rx.recv_timeout(BOUND).ok(),
                Some(7),
                "a concurrent waitFor did not answer the child's status"
            );
        }
        for waiter in waiters {
            waiter.join().expect("the waiting thread ends");
        }
        handles::release::<Mutex<ProcessBuilderState>>(builder);
        handles::release::<SharedProcess>(child);
    }

    /// `waitFor` a second time answers the same status rather than blocking
    /// on a child that is gone.
    #[test]
    fn test_wait_for_is_answerable_twice() {
        let builder = builder_for("exit 5");
        let child = __axle_stdlib_process_ProcessBuilder_start(builder, ptr::null_mut());
        assert_eq!(__axle_stdlib_process_Process_waitFor(child), 5);
        assert_eq!(__axle_stdlib_process_Process_waitFor(child), 5);
        handles::release::<Mutex<ProcessBuilderState>>(builder);
        handles::release::<SharedProcess>(child);
    }

    #[test]
    fn test_captured_stdout_survives_the_child() {
        let builder = builder_for("echo axle-child-marker");
        let child = __axle_stdlib_process_ProcessBuilder_start(builder, ptr::null_mut());
        assert_eq!(__axle_stdlib_process_Process_waitFor(child), 0);
        let out = __axle_stdlib_process_Process_getStdout(child, ptr::null_mut());
        assert!(
            out.as_str().contains("axle-child-marker"),
            "captured stdout was {:?}",
            out.as_str()
        );
        handles::release::<Mutex<ProcessBuilderState>>(builder);
        handles::release::<SharedProcess>(child);
    }

    /// The builder's `setEnv` reaches the child, layered onto what it
    /// inherited.
    #[test]
    fn test_builder_set_env_reaches_the_child() {
        #[cfg(windows)]
        let script = "echo %AXLE_BUILDER_TEST_VAR%";
        #[cfg(unix)]
        let script = "echo $AXLE_BUILDER_TEST_VAR";
        let builder = builder_for(script);
        __axle_stdlib_process_ProcessBuilder___setEnv(
            builder,
            axle("AXLE_BUILDER_TEST_VAR"),
            axle("from-the-builder"),
        );
        let child = __axle_stdlib_process_ProcessBuilder_start(builder, ptr::null_mut());
        __axle_stdlib_process_Process_waitFor(child);
        let out = __axle_stdlib_process_Process_getStdout(child, ptr::null_mut());
        assert!(
            out.as_str().contains("from-the-builder"),
            "the child did not see the override: {:?}",
            out.as_str()
        );
        handles::release::<Mutex<ProcessBuilderState>>(builder);
        handles::release::<SharedProcess>(child);
    }

    /// A child that writes `a\0b` is answered whole, the NUL as `U+FFFD`.
    #[test]
    fn test_captured_text_substitutes_an_interior_nul_and_keeps_the_tail() {
        assert_eq!(text_from_captured(b"a\0b"), "a\u{FFFD}b");
    }

    /// The control: text with no NUL and valid UTF-8 passes through untouched.
    #[test]
    fn test_captured_text_passes_ordinary_text_through() {
        assert_eq!(text_from_captured(b"plain output\n"), "plain output\n");
        assert_eq!(text_from_captured("héllo".as_bytes()), "héllo");
    }

    /// Every accessor answers its documented sentinel on the null handle
    /// rather than dereferencing it.
    #[test]
    fn test_null_handle_answers_the_sentinels() {
        assert_eq!(__axle_stdlib_process_Process_waitFor(0), NO_STATUS);
        assert_eq!(__axle_stdlib_process_Process_exitValue(0), NO_STATUS);
        assert_eq!(__axle_stdlib_process_Process_pid(0), NO_PID);
        assert!(!__axle_stdlib_process_Process_isAlive(0));
        assert!(__axle_stdlib_process_Process_getStdout(0, ptr::null_mut())
            .as_str()
            .is_empty());
        assert!(__axle_stdlib_process_Process_getStderr(0, ptr::null_mut())
            .as_str()
            .is_empty());
        __axle_stdlib_process_Process_destroy(0);
    }
}

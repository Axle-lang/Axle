//! Run a child under a deadline, keeping its terminal, and still measure it.
//!
//! Entry: a prepared [`Command`] and a deadline. Exit: how the run ended and
//! what it cost — wall clock, user and system CPU, peak resident set.
//!
//! # Why this is not [`crate::process::time_command`]
//!
//! That one **captures** stdout and stderr and waits for the child to finish.
//! Both are wrong for a profiled program: a game opens a window and writes to
//! the terminal the user is looking at, and it does not finish — it runs until
//! it is stopped. The profiler that came before this waited on
//! `Command::output()` with the deadline it had been given left unread, so
//! `axle profile` on anything with a main loop printed one line and hung until
//! Ctrl-C, having recorded nothing.
//!
//! So this inherits stdio, polls, and ends the run itself.
//!
//! # How a run is ended, and why in that order
//!
//! A request to stop first, then a kill after a grace period. The order is the
//! whole point: a sampling profiler holds its buffer in memory and writes it out
//! when interrupted, so killing it outright throws the samples away. The same
//! is true of the program's own at-exit reporting. The kill is only the answer
//! for a child that ignored the request.
//!
//! The request is `SIGINT` on unix and, on Windows, a named event the child
//! opens (`AXLE_PROFILE_STOP`): there is no signal to send a process outside the
//! console group, and `TerminateProcess` skips every exit hook.
//!
//! Ctrl-C is the same path. On unix the child leads its own process group, so
//! the terminal's `SIGINT` reaches only the profiler, which catches it,
//! forwards the stop request to the child's group, and goes on to write the
//! report for the samples taken so far; **the profiler does not die with it**.
//! Interrupting a profile is the normal way to end one, not a failure.

use std::io;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// How a supervised run came to an end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    /// The child exited on its own.
    Exited,
    /// The deadline passed and the child was asked to stop.
    TimedOut,
    /// The user interrupted the run.
    Interrupted,
}

/// What a supervised run cost, and how it ended.
#[derive(Debug)]
pub struct Supervised {
    pub ended: Ended,
    pub status: Option<ExitStatus>,
    pub elapsed_ms: f64,
    pub user_ms: Option<f64>,
    pub system_ms: Option<f64>,
    pub max_rss_kb: Option<u64>,
}

/// How often the supervisor looks at a child that is still running.
///
/// A deadline is a coarse instrument — the caller writes it in seconds — so
/// this trades precision for a loop that costs nothing. It is also the
/// latency between Ctrl-C and the report appearing, which is why it is not
/// larger.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// How long a child gets to act on the stop request before it is killed.
///
/// Long enough for a profiler to flush a buffer and for an at-exit report to
/// print; short enough that a hung child does not hold the terminal.
const GRACE: Duration = Duration::from_millis(1500);

/// The `SIGINT` disposition in force before the supervisor replaced it, put back
/// when this is dropped: a failed spawn leaves the same way a finished run does.
#[cfg(unix)]
struct SigintDisposition {
    previous: libc::sighandler_t,
}

#[cfg(unix)]
impl Drop for SigintDisposition {
    fn drop(&mut self) {
        // SAFETY: restoring the disposition captured before the run.
        unsafe { libc::signal(libc::SIGINT, self.previous) };
    }
}

#[cfg(unix)]
pub fn run_supervised(cmd: &mut Command, deadline: Duration) -> io::Result<Supervised> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Set by the `SIGINT` handler. A `static` because that is all a signal
    /// handler may touch: it runs on a borrowed stack with no allocator.
    static INTERRUPTED: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_sigint(_sig: libc::c_int) {
        INTERRUPTED.store(true, Ordering::SeqCst);
    }

    INTERRUPTED.store(false, Ordering::SeqCst);
    // Through a pointer, not straight to an integer: a function *item* is
    // zero-sized, so casting it directly is a coercion the compiler has to
    // infer rather than a value the code names.
    let handler = on_sigint as *const ();
    // SAFETY: `on_sigint` is an `extern "C"` fn that touches one atomic and
    // returns — the only shape a handler may have. The previous disposition
    // is restored when `_disposition` drops.
    let _disposition = SigintDisposition {
        previous: unsafe { libc::signal(libc::SIGINT, handler as libc::sighandler_t) },
    };

    // The child keeps the terminal's output: it is a program the user is
    // watching, and a game with its output swallowed is a game that looks
    // hung. It leads its own process group so the stop request can reach the
    // program a wrapper such as `perf record` started; a background group that
    // read the terminal would be stopped by `SIGTTIN`, so stdin is closed.
    cmd.stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdin(Stdio::null())
        .process_group(0);

    let start = Instant::now();
    let mut child = cmd.spawn()?;
    let pid = child.id() as libc::pid_t;

    let mut signalled: Option<Instant> = None;
    let mut ended = Ended::Exited;
    let outcome = loop {
        let mut wait_status: libc::c_int = 0;
        // SAFETY: `rusage` is written whole by `wait4` when it returns the
        // child's pid, and read only on that branch. `WNOHANG` makes the
        // call non-blocking so the deadline below is observed.
        let mut rusage: libc::rusage = unsafe { std::mem::zeroed() };
        let waited = unsafe { libc::wait4(pid, &mut wait_status, libc::WNOHANG, &mut rusage) };
        if waited == pid {
            break Some((ExitStatus::from_raw(wait_status), rusage));
        }
        if waited < 0 {
            break None;
        }

        let interrupted = INTERRUPTED.load(Ordering::SeqCst);
        let expired = start.elapsed() >= deadline;
        if signalled.is_none() && (interrupted || expired) {
            ended = if interrupted {
                Ended::Interrupted
            } else {
                Ended::TimedOut
            };
            // The whole group: `perf record -- prog` is the child, and the
            // program it is recording is *its* child. Signalling only the
            // first leaves the second running with the terminal.
            // SAFETY: a negative pid addresses the process group; `process_group(0)`
            // at spawn made this child its leader, so the group is its own and
            // never the supervisor's.
            unsafe { libc::kill(-pid, libc::SIGINT) };
            // SAFETY: as above, for the direct child, in case it did not
            // become a group leader.
            unsafe { libc::kill(pid, libc::SIGINT) };
            signalled = Some(Instant::now());
        }
        if let Some(at) = signalled {
            if at.elapsed() >= GRACE {
                // SAFETY: the child has not been reaped — `wait4` above
                // returned 0 — so the pid is still its own.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        std::thread::sleep(POLL_INTERVAL);
    };

    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    let Some((status, rusage)) = outcome else {
        // `wait4` failed: the child is gone and nothing can be read off it.
        let _ = child.try_wait();
        return Ok(Supervised {
            ended,
            status: None,
            elapsed_ms,
            user_ms: None,
            system_ms: None,
            max_rss_kb: None,
        });
    };

    Ok(Supervised {
        ended,
        status: Some(status),
        elapsed_ms,
        user_ms: Some(timeval_ms(rusage.ru_utime)),
        system_ms: Some(timeval_ms(rusage.ru_stime)),
        max_rss_kb: Some(max_rss_kb(rusage.ru_maxrss)),
    })
}

/// `ru_maxrss` in kilobytes.
///
/// Linux reports kilobytes and the BSDs — macOS included — report bytes. The
/// unit is picked by target rather than sniffed, because a wrong guess is a
/// number that is off by 1024 and still looks plausible.
#[cfg(unix)]
fn max_rss_kb(raw: libc::c_long) -> u64 {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        (raw as u64).div_ceil(1024)
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        raw as u64
    }
}

#[cfg(unix)]
fn timeval_ms(tv: libc::timeval) -> f64 {
    tv.tv_sec as f64 * 1000.0 + tv.tv_usec as f64 / 1000.0
}

/// Set by the console control handler, read by the supervision loop.
#[cfg(windows)]
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The console control handler: Ctrl-C and Ctrl-Break end the run and not the
/// profiler, which still has a report to write.
#[cfg(windows)]
unsafe extern "system" fn on_console_control(kind: u32) -> i32 {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};

    if kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT {
        INTERRUPTED.store(true, std::sync::atomic::Ordering::SeqCst);
        return 1;
    }
    0
}

/// A named, manual-reset event the child can open to learn it must stop.
///
/// The name is unique to this supervisor: the process id, and a counter for a
/// process that supervises several runs.
#[cfg(windows)]
struct StopEvent {
    handle: windows_sys::Win32::Foundation::HANDLE,
    name: String,
}

#[cfg(windows)]
impl StopEvent {
    fn create() -> io::Result<Self> {
        use std::ffi::CString;
        use std::process;
        use std::ptr;
        use std::sync::atomic::{AtomicU32, Ordering};

        use windows_sys::Win32::System::Threading::CreateEventA;

        static RUNS: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "Local\\axle-profile-stop-{}-{}",
            process::id(),
            RUNS.fetch_add(1, Ordering::Relaxed)
        );
        let c_name = CString::new(name.as_str()).map_err(io::Error::other)?;
        // SAFETY: `c_name` is NUL-terminated and outlives the call; no security
        // attributes, manual reset, initially unsignalled.
        let handle = unsafe { CreateEventA(ptr::null(), 1, 0, c_name.as_ptr().cast()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { handle, name })
    }

    /// Ask the child to write its dump and stop.
    fn signal(&self) {
        use windows_sys::Win32::System::Threading::SetEvent;

        // SAFETY: `handle` is the open event this value owns.
        unsafe { SetEvent(self.handle) };
    }
}

#[cfg(windows)]
impl Drop for StopEvent {
    fn drop(&mut self) {
        // SAFETY: `handle` is open, and not used after this.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
    }
}

/// The console control handler that turns Ctrl-C into a stop request, removed
/// when this is dropped so a failure between installing it and the end of the run
/// cannot leave the profiler deaf to Ctrl-C.
#[cfg(windows)]
struct ConsoleHandler;

#[cfg(windows)]
impl ConsoleHandler {
    fn install() -> io::Result<Self> {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

        // SAFETY: `on_console_control` touches one atomic and returns. It is
        // removed when the guard drops.
        if unsafe { SetConsoleCtrlHandler(Some(on_console_control), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(ConsoleHandler)
    }
}

#[cfg(windows)]
impl Drop for ConsoleHandler {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

        // SAFETY: removes the handler `install` added.
        unsafe { SetConsoleCtrlHandler(Some(on_console_control), 0) };
    }
}

#[cfg(windows)]
pub fn run_supervised(cmd: &mut Command, deadline: Duration) -> io::Result<Supervised> {
    use std::os::windows::io::AsRawHandle;
    use std::sync::atomic::Ordering;

    use axle_common::abi::runtime_env;
    use windows_sys::Win32::Foundation::{FILETIME, HANDLE};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetProcessTimes;

    let stop = StopEvent::create()?;
    cmd.env(runtime_env::PROFILE_STOP_ENV, &stop.name)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdin(Stdio::inherit());

    INTERRUPTED.store(false, Ordering::SeqCst);
    let _handler = ConsoleHandler::install()?;

    let start = Instant::now();
    let mut child = cmd.spawn()?;
    let handle = child.as_raw_handle() as HANDLE;

    let mut asked: Option<Instant> = None;
    let mut ended = Ended::Exited;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(e) => {
                // A child this supervisor can no longer watch is one nobody will stop.
                stop.signal();
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        }
        let interrupted = INTERRUPTED.load(Ordering::SeqCst);
        if asked.is_none() && (interrupted || start.elapsed() >= deadline) {
            ended = if interrupted {
                Ended::Interrupted
            } else {
                Ended::TimedOut
            };
            stop.signal();
            asked = Some(Instant::now());
        }
        if asked.is_some_and(|at| at.elapsed() >= GRACE) {
            let _ = child.kill();
            break child.wait().ok();
        }
        std::thread::sleep(POLL_INTERVAL);
    };
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut creation, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: `handle` is the child's, live until `child` drops at the end of
    // this function; the four `FILETIME`s are written whole on success.
    let timed =
        unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    let (user_ms, system_ms) = if timed != 0 {
        (Some(filetime_ms(user)), Some(filetime_ms(kernel)))
    } else {
        (None, None)
    };

    // SAFETY: as above; the counters struct is written whole on success and
    // its `cb` field states the size the call may write.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let got = unsafe { GetProcessMemoryInfo(handle, &mut counters, counters.cb) };
    let max_rss_kb = (got != 0).then(|| (counters.PeakWorkingSetSize as u64).div_ceil(1024));

    Ok(Supervised {
        ended,
        status,
        elapsed_ms,
        user_ms,
        system_ms,
        max_rss_kb,
    })
}

/// A `FILETIME` is a count of 100-nanosecond ticks.
#[cfg(windows)]
fn filetime_ms(ft: windows_sys::Win32::Foundation::FILETIME) -> f64 {
    let ticks = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    ticks as f64 / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run that fails before the child exists must leave nothing installed.
    #[cfg(windows)]
    #[test]
    fn test_a_failed_spawn_leaves_no_console_handler_behind() {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

        let mut command = Command::new("axle-no-such-program-for-the-supervisor");
        assert!(run_supervised(&mut command, Duration::from_secs(1)).is_err());
        // SAFETY: asks to remove the handler; the answer says whether it was there.
        let still_installed = unsafe { SetConsoleCtrlHandler(Some(on_console_control), 0) };
        assert_eq!(still_installed, 0, "the handler outlived the failed run");
    }

    /// The child must lead its own group, or the group-wide stop request in
    /// the supervisor addresses a group that does not exist and never reaches
    /// the program a wrapper started.
    #[cfg(unix)]
    #[test]
    fn test_the_child_leads_its_own_process_group() {
        let report = tempfile::NamedTempFile::new().expect("a scratch file");
        let mut command = Command::new("sh");
        command.arg("-c").arg(format!(
            "echo \"$$ $(ps -o pgid= -p $$)\" > {}",
            report.path().display()
        ));
        run_supervised(&mut command, Duration::from_secs(30)).expect("the child runs");
        let written = std::fs::read_to_string(report.path()).expect("the child reported");
        let mut words = written.split_whitespace();
        let (pid, group) = (words.next(), words.next());
        assert!(pid.is_some() && pid == group, "pid and group: {written}");
    }

    /// The same, for the `SIGINT` disposition.
    #[cfg(unix)]
    #[test]
    fn test_a_failed_spawn_restores_the_sigint_disposition() {
        // SAFETY: reads the current disposition and puts it straight back.
        let before = unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
        unsafe { libc::signal(libc::SIGINT, before) };
        let mut command = Command::new("axle-no-such-program-for-the-supervisor");
        assert!(run_supervised(&mut command, Duration::from_secs(1)).is_err());
        // SAFETY: as above.
        let after = unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
        unsafe { libc::signal(libc::SIGINT, after) };
        assert_eq!(before, after, "the disposition outlived the failed run");
    }
}

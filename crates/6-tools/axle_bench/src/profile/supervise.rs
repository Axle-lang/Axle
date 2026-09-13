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
//! `SIGINT` first, then `SIGKILL` after a grace period. The order is the whole
//! point: a sampling profiler holds its buffer in memory and writes it out
//! when interrupted, so killing it outright throws the samples away. The same
//! is true of the program's own at-exit reporting. `SIGKILL` is only the
//! answer for a child that ignored the first signal.
//!
//! Ctrl-C is the same path. The terminal sends `SIGINT` to the whole
//! foreground group, so the child already has it; what this adds is that
//! **the profiler does not die with it** — it catches the signal, stops
//! waiting, and goes on to write the report for the samples taken so far.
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

/// How long a child gets to act on `SIGINT` before it is killed.
///
/// Long enough for a profiler to flush a buffer and for an at-exit report to
/// print; short enough that a hung child does not hold the terminal.
///
/// Unix only: Windows has no signal to ask with, so the deadline there goes
/// straight to `TerminateProcess` and there is nothing to wait out.
#[cfg(unix)]
const GRACE: Duration = Duration::from_millis(1500);

#[cfg(unix)]
pub fn run_supervised(cmd: &mut Command, deadline: Duration) -> io::Result<Supervised> {
    use std::os::unix::process::ExitStatusExt;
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
    // is restored before returning.
    let previous = unsafe { libc::signal(libc::SIGINT, handler as libc::sighandler_t) };

    // The child keeps the terminal: it is a program the user is watching,
    // and a game with its output swallowed is a game that looks hung.
    cmd.stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdin(Stdio::inherit());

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
            // SAFETY: a negative pid addresses the process group, and the
            // group is the one this child leads.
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
    // SAFETY: restoring the disposition captured before the run.
    unsafe { libc::signal(libc::SIGINT, previous) };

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

#[cfg(windows)]
pub fn run_supervised(cmd: &mut Command, deadline: Duration) -> io::Result<Supervised> {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::{FILETIME, HANDLE};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetProcessTimes;

    cmd.stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdin(Stdio::inherit());

    let start = Instant::now();
    let mut child = cmd.spawn()?;
    let handle = child.as_raw_handle() as HANDLE;

    let mut ended = Ended::Exited;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if start.elapsed() >= deadline {
            ended = Ended::TimedOut;
            // Windows has no `SIGINT` to send a process that is not sharing
            // this console group, and `TerminateProcess` is what `kill` means
            // here. A sampler that buffers in the child therefore loses what
            // it had — the built-in sampler writes as it goes for that
            // reason.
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

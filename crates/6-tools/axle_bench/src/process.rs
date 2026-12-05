//! Cross-platform child-process timing — wall-clock + user/system CPU.
//!
//! [`time_command`] mirrors what hyperfine reports: wall-clock from
//! `Instant::now()` taken around `spawn()` / `wait()`, plus user-mode
//! and kernel-mode CPU time pulled from the OS scheduler:
//!
//! - **Windows**: `GetProcessTimes` on the child handle right after
//!   `wait()` returns. The handle is still valid until it's dropped,
//!   so the timing read is race-free.
//! - **Unix**: `wait4(pid, …, &mut rusage)` rolls the wait and the
//!   resource read into one syscall, giving exact per-child user /
//!   system time.
//!
//! On any other target (Wasm) we fall back to wall-clock only and return
//! `None` for user/system.

use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::Instant;

/// Result of timing a single child invocation.
#[derive(Debug)]
pub struct RunOutcome {
    /// Wall-clock time from spawn to exit, in milliseconds.
    pub elapsed_ms: f64,
    /// User-mode CPU time consumed by the child. `None` when the host
    /// OS doesn't expose it.
    pub user_ms: Option<f64>,
    /// Kernel-mode CPU time consumed by the child. `None` when the
    /// host OS doesn't expose it.
    pub system_ms: Option<f64>,
    /// Peak resident-set size of the child, in **kilobytes**. `None`
    /// when the host OS doesn't expose it. Sourced from
    /// `GetProcessMemoryInfo().PeakWorkingSetSize` on Windows and
    /// `wait4().rusage.ru_maxrss` on Unix (with the macOS bytes →
    /// KB conversion handled in [`time_command_unix_wait4`]).
    pub max_rss_kb: Option<u64>,
    /// How the child exited.
    pub status: ExitStatus,
    /// Everything the child wrote to its standard output.
    pub stdout: Vec<u8>,
    /// Everything the child wrote to its standard error.
    pub stderr: Vec<u8>,
}

/// Read a child's stdout and stderr to EOF **concurrently**.
///
/// Draining one pipe before the other deadlocks when the child fills the
/// undrained one: it blocks on its write, never closes the pipe being read,
/// and the parent waits on that pipe forever. stderr is therefore read on a
/// helper thread while the caller's thread reads stdout.
fn drain_pipes(child: &mut Child) -> (Vec<u8>, Vec<u8>) {
    let stderr_reader = child.stderr.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let mut stdout_buf = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_end(&mut stdout_buf);
    }
    let stderr_buf = stderr_reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    (stdout_buf, stderr_buf)
}

impl RunOutcome {
    /// Repackage as the standard library's [`Output`], dropping the timings.
    pub fn into_output(self) -> Output {
        Output {
            status: self.status,
            stdout: self.stdout,
            stderr: self.stderr,
        }
    }
}

/// Run `cmd` to completion and report wall-clock, CPU time and peak memory,
/// with both output streams captured.
///
/// # Errors
///
/// The `io::Error` from spawning or waiting on the child.
#[cfg(windows)]
pub fn time_command(cmd: &mut Command) -> io::Result<RunOutcome> {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::{FILETIME, HANDLE};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetProcessTimes;

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let start = Instant::now();
    let mut child = cmd.spawn()?;
    // Snapshot the raw handle *before* `wait_with_output` consumes
    // `child`: the underlying HANDLE stays valid until the
    // `ChildStdout`/`Child` drop chain runs, so wait first, then read
    // `GetProcessTimes` against the still-live handle while we read the
    // pipes ourselves.
    let handle = child.as_raw_handle() as HANDLE;

    let (stdout_buf, stderr_buf) = drain_pipes(&mut child);
    let status = child.wait()?;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    let mut creation = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut kernel = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut user = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: `handle` is the live process handle owned by `child`,
    // valid until `child` is dropped at end of scope. The four
    // FILETIME locals are zeroed and `GetProcessTimes` overwrites
    // them whole on success.
    let ok = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };

    let (user_ms, system_ms) = if ok != 0 {
        (Some(filetime_to_ms(&user)), Some(filetime_to_ms(&kernel)))
    } else {
        (None, None)
    };

    // Peak working-set size — captured on the same still-live handle.
    // `GetProcessMemoryInfo` writes the full struct on success;
    // failure is non-fatal and downgrades the field to `None`.
    // SAFETY: `PROCESS_MEMORY_COUNTERS` is a plain C struct of integers, for
    // which the all-zero bit pattern is a valid value.
    let mut mem: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    mem.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `handle` is the still-live process handle; `mem` is a
    // fully writable local with `cb` set to its own size. The call
    // either succeeds (writes every field) or fails (we leave the
    // zeroed struct alone and surface `None`).
    let mem_ok = unsafe { GetProcessMemoryInfo(handle, &mut mem, mem.cb) };
    let max_rss_kb = if mem_ok != 0 {
        // PeakWorkingSetSize is in bytes — convert to KB to match the
        // Linux `ru_maxrss` unit users see in `time -v` output.
        Some(mem.PeakWorkingSetSize as u64 / 1024)
    } else {
        None
    };

    Ok(RunOutcome {
        elapsed_ms,
        user_ms,
        system_ms,
        max_rss_kb,
        status,
        stdout: stdout_buf,
        stderr: stderr_buf,
    })
}

#[cfg(windows)]
fn filetime_to_ms(ft: &windows_sys::Win32::Foundation::FILETIME) -> f64 {
    // FILETIME is in 100-nanosecond ticks since 1601 (or, for process
    // CPU times, since process creation). 10_000 ticks = 1 ms.
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    ticks as f64 / 10_000.0
}

/// Run `cmd` to completion and report wall-clock, CPU time and peak memory,
/// with both output streams captured.
///
/// # Errors
///
/// The `io::Error` from spawning or waiting on the child.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn time_command(cmd: &mut Command) -> io::Result<RunOutcome> {
    time_command_unix_wait4(cmd)
}

/// Run `cmd` to completion and report wall-clock, CPU time and peak memory,
/// with both output streams captured. macOS exposes `wait4` too (it is
/// BSD-derived), so the Linux path serves it.
///
/// # Errors
///
/// The `io::Error` from spawning or waiting on the child.
#[cfg(target_os = "macos")]
pub fn time_command(cmd: &mut Command) -> io::Result<RunOutcome> {
    time_command_unix_wait4(cmd)
}

#[cfg(unix)]
fn time_command_unix_wait4(cmd: &mut Command) -> io::Result<RunOutcome> {
    use std::os::unix::process::ExitStatusExt;

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let start = Instant::now();
    let mut child = cmd.spawn()?;
    let pid = child.id() as libc::pid_t;

    let (stdout_buf, stderr_buf) = drain_pipes(&mut child);

    let mut wait_status: libc::c_int = 0;
    // SAFETY: `rusage` is fully written by `wait4` on success; we
    // read its fields only when the call returned the child pid.
    let mut rusage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `wait4` is async-signal-safe and writes both
    // `wait_status` and `rusage`. We pass `0` flags (block until
    // exit) and the child pid we just spawned.
    let waited = unsafe { libc::wait4(pid, &mut wait_status, 0, &mut rusage) };
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    if waited < 0 {
        return Err(io::Error::last_os_error());
    }

    let status = ExitStatus::from_raw(wait_status);
    let user_ms = Some(timeval_to_ms(rusage.ru_utime));
    let system_ms = Some(timeval_to_ms(rusage.ru_stime));
    // `ru_maxrss` is the peak resident-set size — KB on Linux but
    // **bytes** on macOS and the rest of the BSD family; normalise to KB
    // so report consumers don't have to know the host, picking the unit
    // by `target_os`.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let max_rss_kb = Some((rusage.ru_maxrss as u64).div_ceil(1024));
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let max_rss_kb = Some(rusage.ru_maxrss as u64);

    Ok(RunOutcome {
        elapsed_ms,
        user_ms,
        system_ms,
        max_rss_kb,
        status,
        stdout: stdout_buf,
        stderr: stderr_buf,
    })
}

#[cfg(unix)]
fn timeval_to_ms(tv: libc::timeval) -> f64 {
    tv.tv_sec as f64 * 1000.0 + tv.tv_usec as f64 / 1000.0
}

/// Wall-clock-only fallback for targets with neither `GetProcessTimes` nor
/// `wait4`.
///
/// # Errors
///
/// The `io::Error` from spawning the child.
#[cfg(not(any(windows, unix)))]
pub fn time_command(cmd: &mut Command) -> io::Result<RunOutcome> {
    let start = Instant::now();
    let output = cmd.output()?;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    Ok(RunOutcome {
        elapsed_ms,
        user_ms: None,
        system_ms: None,
        max_rss_kb: None,
        status: output.status,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// Bytes the child writes to stderr: far above any pipe buffer, so a reader
    /// that drains stdout first never gets to see stdout close.
    const STDERR_FLOOD_BYTES: usize = 1 << 20;

    /// How long the flood child may take before the read is declared stuck.
    const DEADLOCK_TIMEOUT: Duration = Duration::from_secs(60);

    #[cfg(unix)]
    fn flooding_child() -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(format!("head -c {STDERR_FLOOD_BYTES} /dev/zero >&2"));
        cmd
    }

    #[cfg(windows)]
    fn flooding_child() -> Command {
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-Command"]).arg(format!(
            "[Console]::Error.Write('x' * {STDERR_FLOOD_BYTES})"
        ));
        cmd
    }

    #[test]
    fn test_time_command_stderr_flood_completes_without_deadlock() {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(time_command(&mut flooding_child()));
        });
        let outcome = rx
            .recv_timeout(DEADLOCK_TIMEOUT)
            .expect("reading stdout before stderr deadlocks on a stderr flood")
            .expect("the child spawns");
        assert!(outcome.stderr.len() >= STDERR_FLOOD_BYTES);
    }
}

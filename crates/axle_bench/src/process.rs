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
//! On any other target (Wasm, exotic Unix without `wait4`) we fall
//! back to wall-clock only and return `None` for user/system.

use std::io;
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::Instant;

/// Result of timing a single child invocation.
#[derive(Debug)]
pub struct RunOutcome {
    pub elapsed_ms: f64,
    /// User-mode CPU time consumed by the child. `None` when the host
    /// OS doesn't expose it.
    pub user_ms: Option<f64>,
    /// Kernel-mode CPU time consumed by the child. `None` when the
    /// host OS doesn't expose it.
    pub system_ms: Option<f64>,
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl RunOutcome {
    pub fn into_output(self) -> Output {
        Output {
            status: self.status,
            stdout: self.stdout,
            stderr: self.stderr,
        }
    }
}

#[cfg(windows)]
pub fn time_command(cmd: &mut Command) -> io::Result<RunOutcome> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{FILETIME, HANDLE};
    use windows_sys::Win32::System::Threading::GetProcessTimes;

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let start = Instant::now();
    let mut child = cmd.spawn()?;
    // Snapshot the raw handle *before* `wait_with_output` consumes
    // `child` — the underlying HANDLE stays valid until the
    // `ChildStdout`/`Child` drop chain runs, which is after we've
    // pulled user/system from it inside `wait_with_output`'s closure.
    // We instead call `wait_with_output` directly and read the timer
    // through a kept pid using `OpenProcess`, but the simpler path is:
    // wait, then `GetProcessTimes` against the still-live handle held
    // by `child` — `wait_with_output` consumes it, so we order the
    // calls manually.
    let handle = child.as_raw_handle() as HANDLE;

    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    if let Some(mut s) = child.stdout.take() {
        use std::io::Read;
        let _ = s.read_to_end(&mut stdout_buf);
    }
    if let Some(mut s) = child.stderr.take() {
        use std::io::Read;
        let _ = s.read_to_end(&mut stderr_buf);
    }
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
    // FILETIME locals are uninitialised but `GetProcessTimes` writes
    // them whole on success.
    let ok = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };

    let (user_ms, system_ms) = if ok != 0 {
        (Some(filetime_to_ms(&user)), Some(filetime_to_ms(&kernel)))
    } else {
        (None, None)
    };

    Ok(RunOutcome {
        elapsed_ms,
        user_ms,
        system_ms,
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

#[cfg(all(unix, not(target_os = "macos")))]
pub fn time_command(cmd: &mut Command) -> io::Result<RunOutcome> {
    time_command_unix_wait4(cmd)
}

// macOS exposes `wait4` too (it's BSD-derived), so the same path works.
#[cfg(target_os = "macos")]
pub fn time_command(cmd: &mut Command) -> io::Result<RunOutcome> {
    time_command_unix_wait4(cmd)
}

#[cfg(unix)]
fn time_command_unix_wait4(cmd: &mut Command) -> io::Result<RunOutcome> {
    use std::io::Read;
    use std::os::unix::process::ExitStatusExt;

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let start = Instant::now();
    let mut child = cmd.spawn()?;
    let pid = child.id() as libc::pid_t;

    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_end(&mut stdout_buf);
    }
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_end(&mut stderr_buf);
    }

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

    Ok(RunOutcome {
        elapsed_ms,
        user_ms,
        system_ms,
        status,
        stdout: stdout_buf,
        stderr: stderr_buf,
    })
}

#[cfg(unix)]
fn timeval_to_ms(tv: libc::timeval) -> f64 {
    tv.tv_sec as f64 * 1000.0 + tv.tv_usec as f64 / 1000.0
}

#[cfg(not(any(windows, unix)))]
pub fn time_command(cmd: &mut Command) -> io::Result<RunOutcome> {
    let start = Instant::now();
    let output = cmd.output()?;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    Ok(RunOutcome {
        elapsed_ms,
        user_ms: None,
        system_ms: None,
        status: output.status,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

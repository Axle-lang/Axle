//! Running a built sample under a watchdog — the half every harness that
//! executes a program shares.
//!
//! Three hazards shape this file. A deadlocking `spawn` / `await` /
//! `synchronized` sample never exits, so the child needs a ceiling. A sample
//! that writes more than a pipe buffer fills it and blocks on its own write,
//! which a watchdog polling only `try_wait` reads as a hang — so both pipes are
//! drained from the moment the child starts. And `cargo test` runs one binary's
//! test functions concurrently, so a run holds a [`PermitGuard`] like every
//! other heavy span: the child is one core's worth of work, and the pool is the
//! only thing keeping a host from being handed several times the core count.
//!
//! Entry invariant: an executable path and a ceiling. Exit invariant: either
//! the child's own exit status with both streams complete, or [`RunOutcome::TimedOut`]
//! after a kill — never a run still in flight.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::parallel::PermitGuard;

/// The interval the first poll waits, and the shortest.
const FIRST_POLL: Duration = Duration::from_micros(200);

/// The interval the doubling stops at: a sample that runs for seconds need not
/// be noticed within a microsecond, and spinning on a core the compiler wants is
/// a cost the watchdog must not add.
const MAX_POLL: Duration = Duration::from_millis(50);

/// How long a built sample is given before its run is called hung.
///
/// Not a performance bound: it catches only a run that will not end. A
/// deadlock never terminates whatever the ceiling, so a high bound costs
/// nothing on a real bug and spares a CPU-starved binary on a contended host.
pub(crate) const RUN_TIMEOUT: Duration = Duration::from_secs(120);

/// What running a program produced.
pub(crate) enum RunOutcome {
    /// The program exited on its own. `code` is the status as the platform
    /// reports it — reading it as the corpus's one-byte exit convention is
    /// [`crate::support::normalize_exit_code`], which belongs beside the
    /// headers written against that convention rather than here.
    Exited {
        code: Option<i32>,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
    /// The program was still running at the deadline, and was killed. Reporting
    /// this as a distinct outcome rather than as "no exit code" is what lets a
    /// caller count it as a difference from every real exit code — so a sample
    /// that turns from terminating into hanging is a failure, not a hung suite.
    TimedOut,
}

/// Run `exe`, capturing both streams, and give up after `timeout`.
pub(crate) fn run_under_watchdog(exe: &Path, timeout: Duration) -> RunOutcome {
    run_under_watchdog_with_env(exe, timeout, &[])
}

/// [`run_under_watchdog`] with `envs` added to the child's environment — for a
/// sample whose behaviour is a function of a variable the run must pin.
pub(crate) fn run_under_watchdog_with_env(
    exe: &Path,
    timeout: Duration,
    envs: &[(&str, &str)],
) -> RunOutcome {
    let _run = PermitGuard::weighted(1);

    let mut child = match Command::new(exe)
        .envs(envs.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => panic!("failed to spawn {}: {}", exe.display(), e),
    };
    // The pipes leave the `Child` here on purpose: a reader that only starts
    // once the child has exited finds the pipe full and its writer blocked, and
    // the watchdog cannot tell that stall from the sample's own.
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());

    let deadline = Instant::now() + timeout;
    let mut wait = FIRST_POLL;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return RunOutcome::Exited {
                    code: status.code(),
                    stdout: collect(stdout),
                    stderr: collect(stderr),
                }
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    // The readers are not joined: a grandchild that inherited
                    // the write end keeps `read_to_end` parked through the
                    // kill, and the deadline has already decided the verdict.
                    return RunOutcome::TimedOut;
                }
                thread::sleep(wait);
                wait = (wait * 2).min(MAX_POLL);
            }
            Err(e) => panic!("wait {}: {}", exe.display(), e),
        }
    }
}

/// Read one pipe to its end on a thread of its own, so the child never blocks
/// on a full buffer and the bytes exist whenever the caller asks for them.
fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            // A read error still leaves whatever arrived in `buf`, and those
            // bytes are what the caller compares — a panic here would turn a
            // stream the program closed early into a harness failure.
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    })
}

/// The bytes one pipe produced. The exit status alone does not say the output
/// is complete: the reader finishes when the write end closes, which the child
/// having exited does not by itself guarantee.
fn collect(reader: thread::JoinHandle<Vec<u8>>) -> Vec<u8> {
    reader.join().expect(
        "a pipe reader holds a buffer and a read loop, so it only unwinds on allocation failure",
    )
}

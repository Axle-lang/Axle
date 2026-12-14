//! Layer: L4 — Handlers.
//!
//! Bounded execution: compile a [`Unit`] to a native binary in the
//! sandbox, run it under a hard timeout with drained stdout/stderr, and
//! return exit + captured output. Reader threads drain the pipes so a
//! chatty program never dead-locks; output past the cap is discarded and
//! flagged. Mirrors the integration harness's spawn/deadline/kill shape.
//!
//! Entry: `run(unit, opt, args)`.

use std::env::consts;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fs, path, process, thread};

use serde_json::{json, Value};

use axle_codegen::{FinalArtifact, OptLevel};

use crate::compile::{codegen_fail, Unit};
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::sandbox;

/// Captured stream cap (bytes) — output beyond this is dropped + flagged.
const MAX_OUTPUT: usize = 256 * 1024;
/// Default execution timeout when the caller gives none.
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
/// Poll interval while waiting for the child to exit.
const POLL_MS: u64 = 10;
/// How long the drains get to reach end of stream once the child is gone. A
/// process the child started can inherit the pipes and outlive it; waiting for
/// its end of stream would hold the call past its own timeout.
const DRAIN_GRACE_MS: u64 = 500;

static RUN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// What one stream has delivered so far, shared with its reader thread so a
/// stream that never ends still yields what it wrote.
#[derive(Default)]
struct Capture {
    kept: Vec<u8>,
    truncated: bool,
}

/// A thread reading one child stream into a [`Capture`].
struct Drain {
    capture: Arc<Mutex<Capture>>,
    reader: thread::JoinHandle<()>,
}

impl Drain {
    /// Read `source` to end of stream on a thread, keeping at most
    /// `MAX_OUTPUT` bytes but still draining the rest so the child never
    /// blocks on a full pipe.
    fn start<R: Read + Send + 'static>(mut source: R) -> Self {
        let capture = Arc::new(Mutex::new(Capture::default()));
        let sink = Arc::clone(&capture);
        let reader = thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match source.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => sink
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .absorb(&buf[..n]),
                }
            }
        });
        Self { capture, reader }
    }

    /// The text read, waiting at most `grace` for the stream to end. A stream
    /// still open after that is reported as what it wrote so far, and its
    /// thread is left to finish when the last holder of the pipe closes it.
    fn finish(self, grace: Duration) -> (String, bool) {
        let deadline = Instant::now() + grace;
        while !self.reader.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(POLL_MS));
        }
        let capture = self.capture.lock().unwrap_or_else(PoisonError::into_inner);
        (
            String::from_utf8_lossy(&capture.kept).into_owned(),
            capture.truncated,
        )
    }
}

impl Capture {
    /// Keep `chunk` up to the cap and flag what does not fit.
    fn absorb(&mut self, chunk: &[u8]) {
        let room = MAX_OUTPUT.saturating_sub(self.kept.len());
        let take = room.min(chunk.len());
        self.kept.extend_from_slice(&chunk[..take]);
        if take < chunk.len() {
            self.truncated = true;
        }
    }
}

/// Compile `unit` to a binary and run it, bounded. `opt` is the codegen
/// optimisation level; `args` supplies `timeout_ms`, program `args`, and
/// `stdin`.
pub fn run(unit: &Unit, opt: OptLevel, args: &Value) -> Envelope {
    let request = match RunRequest::of_args(args) {
        Ok(request) => request,
        Err(message) => return sandbox::bad_arg(message),
    };
    let dir = sandbox::base_dir().join("run");
    if let Err(e) = fs::create_dir_all(&dir) {
        return Envelope::new(Verdict::Broken, format!("sandbox unavailable: {e}"))
            .with_error(ErrorInfo::toolchain("E_SANDBOX_IO", format!("{e}")));
    }
    let nonce = RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let exe = dir.join(format!(
        "axle_run_{}_{}{}",
        process::id(),
        nonce,
        consts::EXE_SUFFIX
    ));

    if let Err(errors) = unit
        .link_into(unit.compiler("mcp_run", opt))
        .with_final_exe(FinalArtifact::Executable)
        .compile_hir_to_binary(&unit.hir, &exe, None)
    {
        return codegen_fail(&errors, &unit.source);
    }

    let outcome = spawn_and_capture(&exe, request, args);
    // Best-effort cleanup: the sandbox is disposable anyway.
    let _ = fs::remove_file(&exe);
    outcome
}

/// The bounds and program arguments a run request carries.
#[derive(Debug)]
struct RunRequest {
    timeout_ms: u64,
    prog_args: Vec<String>,
}

impl RunRequest {
    /// Read `timeout_ms` and `args`. A value of the wrong shape is refused rather
    /// than defaulted or dropped: a mistyped timeout would run under a bound the
    /// caller did not choose, and a dropped argument would run another program.
    fn of_args(args: &Value) -> Result<Self, String> {
        let timeout_ms = match args.get("timeout_ms") {
            None | Some(Value::Null) => DEFAULT_TIMEOUT_MS,
            Some(value) => value.as_u64().ok_or_else(|| {
                format!("`timeout_ms` must be a non-negative integer, got {value}")
            })?,
        };
        let prog_args = match args.get("args") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(entries)) => entries
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    entry
                        .as_str()
                        .map(str::to_string)
                        .ok_or_else(|| format!("`args[{index}]` must be a string, got {entry}"))
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(other) => return Err(format!("`args` must be an array of strings, got {other}")),
        };
        Ok(Self {
            timeout_ms,
            prog_args,
        })
    }
}

/// Spawn the built binary, drain its output on threads, and enforce the
/// timeout by killing a child that outlives the deadline.
fn spawn_and_capture(exe: &path::Path, request: RunRequest, args: &Value) -> Envelope {
    let RunRequest {
        timeout_ms,
        prog_args,
    } = request;
    let stdin_data = args.get("stdin").and_then(Value::as_str);

    let mut command = Command::new(exe);
    command
        .args(&prog_args)
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Envelope::new(Verdict::Broken, format!("cannot execute: {e}"))
                .with_error(ErrorInfo::toolchain("E_SPAWN", format!("{e}")))
        }
    };

    // The drains start before the stdin write, and the write runs on its own
    // thread: a child that fills its stdout pipe while stdin is still being
    // fed would otherwise block both ends, and the deadline below would never
    // be reached.
    let out_drain = child.stdout.take().map(Drain::start);
    let err_drain = child.stderr.take().map(Drain::start);
    let stdin_handle = match (stdin_data, child.stdin.take()) {
        (Some(data), Some(mut sink)) => {
            let bytes = data.as_bytes().to_vec();
            Some(thread::spawn(move || {
                let _ = sink.write_all(&bytes);
            }))
        }
        _ => None,
    };

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut timed_out = false;
    let mut exit_code: Option<i32> = None;
    let mut status_error: Option<String> = None;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break;
                }
                thread::sleep(Duration::from_millis(POLL_MS));
            }
            // A child whose status cannot be read is still a child: kill it so
            // the drains see their pipes close instead of waiting forever.
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                status_error = Some(e.to_string());
                break;
            }
        }
    }

    if let Some(handle) = stdin_handle {
        let _ = handle.join();
    }
    let grace = Duration::from_millis(DRAIN_GRACE_MS);
    let (stdout, out_trunc) = out_drain.map(|d| d.finish(grace)).unwrap_or_default();
    let (stderr, err_trunc) = err_drain.map(|d| d.finish(grace)).unwrap_or_default();
    let truncated = out_trunc || err_trunc;

    if let Some(reason) = status_error {
        return Envelope::new(
            Verdict::Broken,
            format!("cannot read the program's status: {reason}"),
        )
        .with_error(ErrorInfo::toolchain("E_SPAWN", reason));
    }

    if timed_out {
        return Envelope::new(
            Verdict::Blocked,
            format!("timed out after {timeout_ms} ms — process killed"),
        )
        .with_data(json!({ "stdout": stdout, "stderr": stderr, "timeout_ms": timeout_ms }))
        .truncated(truncated)
        .with_error(ErrorInfo::tool(
            "E_TIMEOUT",
            "the program exceeded the time budget",
        ));
    }

    let verdict = match exit_code {
        Some(0) => Verdict::Pass,
        _ => Verdict::Fail,
    };
    let summary = match exit_code {
        Some(code) => format!("exit {code}"),
        None => "terminated without a code (signal)".to_string(),
    };
    Envelope::new(verdict, summary)
        .with_data(json!({ "exit": exit_code, "stdout": stdout, "stderr": stderr }))
        .truncated(truncated)
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::mpsc;

    use serde_json::json;

    use super::*;

    #[test]
    fn test_run_request_absent_fields_take_the_defaults() {
        let request = RunRequest::of_args(&json!({})).expect("no field is valid");
        assert_eq!(request.timeout_ms, DEFAULT_TIMEOUT_MS);
        assert!(request.prog_args.is_empty());
    }

    #[test]
    fn test_run_request_refuses_a_non_integer_timeout() {
        for timeout in [json!("500"), json!(-1), json!(1.5), json!(true)] {
            let err = RunRequest::of_args(&json!({ "timeout_ms": timeout }))
                .expect_err("a mistyped timeout is refused");
            assert!(err.contains("`timeout_ms`"), "{err}");
        }
    }

    #[test]
    fn test_run_request_refuses_a_non_string_argument_naming_its_index() {
        let err = RunRequest::of_args(&json!({ "args": ["a", 7] }))
            .expect_err("a dropped argument would run another program");
        assert!(err.contains("`args[1]`"), "{err}");
        assert!(RunRequest::of_args(&json!({ "args": "a" })).is_err());
    }

    /// A stream that delivers one chunk and then stays open, as a pipe does
    /// while a process the child started still holds it.
    struct OpenAfter {
        chunk: Option<&'static [u8]>,
        release: mpsc::Receiver<()>,
    }

    impl Read for OpenAfter {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.chunk.take() {
                Some(chunk) => {
                    buf[..chunk.len()].copy_from_slice(chunk);
                    Ok(chunk.len())
                }
                None => {
                    let _ = self.release.recv();
                    Ok(0)
                }
            }
        }
    }

    #[test]
    fn test_drain_finish_returns_what_an_open_stream_wrote_within_the_grace() {
        let (hold, release) = mpsc::channel::<()>();
        let drain = Drain::start(OpenAfter {
            chunk: Some(b"partial"),
            release,
        });

        let started = Instant::now();
        let (text, truncated) = drain.finish(Duration::from_millis(100));

        assert_eq!(text, "partial");
        assert!(!truncated);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "an open stream must not hold the call"
        );
        drop(hold);
    }

    #[test]
    fn test_drain_flags_output_past_the_cap_as_truncated() {
        let big = vec![b'x'; MAX_OUTPUT + 10];
        let drain = Drain::start(io::Cursor::new(big));
        let (text, truncated) = drain.finish(Duration::from_secs(5));
        assert_eq!(text.len(), MAX_OUTPUT);
        assert!(truncated);
    }
}

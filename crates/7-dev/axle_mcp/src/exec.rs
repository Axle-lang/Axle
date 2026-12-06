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
use std::time::{Duration, Instant};
use std::{fs, path, process, thread};

use serde_json::{json, Value};

use axle_codegen::{FinalArtifact, OptLevel};

use crate::compile::{codegen_fail, make_compiler, Unit};
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::sandbox;

/// Captured stream cap (bytes) — output beyond this is dropped + flagged.
const MAX_OUTPUT: usize = 256 * 1024;
/// Default execution timeout when the caller gives none.
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
/// Poll interval while waiting for the child to exit.
const POLL_MS: u64 = 10;

static RUN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Read a child stream to EOF, keeping at most `MAX_OUTPUT` bytes but
/// still draining the rest so the child never blocks on a full pipe.
fn drain_capped<R: Read>(mut reader: R) -> (String, bool) {
    let mut kept: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    let mut truncated = false;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if kept.len() < MAX_OUTPUT {
                    let room = MAX_OUTPUT - kept.len();
                    let take = room.min(n);
                    kept.extend_from_slice(&buf[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (String::from_utf8_lossy(&kept).into_owned(), truncated)
}

/// Compile `unit` to a binary and run it, bounded. `opt` is the codegen
/// optimisation level; `args` supplies `timeout_ms`, program `args`, and
/// `stdin`.
pub fn run(unit: &Unit, opt: OptLevel, args: &Value) -> Envelope {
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
        .link_into(make_compiler("mcp_run", opt))
        .with_final_exe(FinalArtifact::Executable)
        .compile_hir_to_binary(&unit.hir, &exe, None)
    {
        return codegen_fail(&errors, &unit.source);
    }

    let outcome = spawn_and_capture(&exe, args);
    // Best-effort cleanup: the sandbox is disposable anyway.
    let _ = fs::remove_file(&exe);
    outcome
}

/// Spawn the built binary, drain its output on threads, and enforce the
/// timeout by killing a child that outlives the deadline.
fn spawn_and_capture(exe: &path::Path, args: &Value) -> Envelope {
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TIMEOUT_MS);
    let prog_args: Vec<String> = args
        .get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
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
    let out_handle = child
        .stdout
        .take()
        .map(|s| thread::spawn(move || drain_capped(s)));
    let err_handle = child
        .stderr
        .take()
        .map(|s| thread::spawn(move || drain_capped(s)));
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
    let (stdout, out_trunc) = out_handle.and_then(|h| h.join().ok()).unwrap_or_default();
    let (stderr, err_trunc) = err_handle.and_then(|h| h.join().ok()).unwrap_or_default();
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

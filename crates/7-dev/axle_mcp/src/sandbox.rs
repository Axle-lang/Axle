//! Layer: L4 — Handlers.
//!
//! Throwaway workspace under the OS temp directory (`<tmp>/axle-mcp/
//! <session>/`): the agent writes and runs disposable Axle without
//! touching the repo or asking a human. Every path is confined to the
//! base directory — a session/name with a separator or `..` is rejected,
//! so no write ever escapes the sandbox.
//!
//! Entry: the `sandbox.*` tools call `new_session` / `write` / `list` /
//! `clean`.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs, process};

use serde_json::{json, Value};

use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Root of the sandbox tree, under the OS temp directory
/// (`std::env::temp_dir()`), so it never pollutes the working directory.
pub fn base_dir() -> PathBuf {
    env::temp_dir().join("axle-mcp")
}

/// Windows device names: a file with one of these stems is a device handle,
/// not a file, whatever its extension.
const RESERVED_DEVICE_STEMS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Accept a single path component (session or file name): letters, digits,
/// `-`, `_`, `.` only, never `.` itself, a `..` traversal or a Windows device
/// name. Returns the cleaned component or `None` if it is unsafe.
fn safe_component(s: &str) -> Option<String> {
    let stem = s.split('.').next().unwrap_or_default();
    let is_device = RESERVED_DEVICE_STEMS
        .iter()
        .any(|device| device.eq_ignore_ascii_case(stem));
    let ok = !s.is_empty()
        && s != "."
        && !s.contains("..")
        && !is_device
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    ok.then(|| s.to_string())
}

pub(crate) fn bad_arg(message: impl Into<String>) -> Envelope {
    let message = message.into();
    Envelope::new(Verdict::Fail, message.clone()).with_error(ErrorInfo::tool("E_BAD_ARGS", message))
}

fn io_broken(message: impl Into<String>) -> Envelope {
    let message = message.into();
    Envelope::new(Verdict::Broken, message.clone())
        .with_error(ErrorInfo::toolchain("E_SANDBOX_IO", message))
}

/// Generate a process-unique session name when the caller supplies none.
fn generate_session() -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("s{}-{}", process::id(), n)
}

/// `sandbox.new` — create (or ensure) a session directory.
pub fn new_session(args: &Value) -> Envelope {
    let session = match args.get("session").and_then(Value::as_str) {
        Some(s) => match safe_component(s) {
            Some(s) => s,
            None => return bad_arg(format!("invalid session name: `{s}`")),
        },
        None => generate_session(),
    };
    let dir = base_dir().join(&session);
    match fs::create_dir_all(&dir) {
        Ok(()) => Envelope::new(Verdict::Created, format!("sandbox `{session}` ready"))
            .with_data(json!({ "session": session, "path": dir.display().to_string() })),
        Err(e) => io_broken(format!("cannot create sandbox: {e}")),
    }
}

/// `sandbox.write` — materialise a disposable `.axle` file in a session.
pub fn write(args: &Value) -> Envelope {
    let Some(session) = args
        .get("session")
        .and_then(Value::as_str)
        .and_then(safe_component)
    else {
        return bad_arg("argument `session` required (safe component name)");
    };
    let Some(name) = args
        .get("name")
        .and_then(Value::as_str)
        .and_then(safe_component)
    else {
        return bad_arg("argument `name` required (safe file name)");
    };
    let Some(source) = args.get("source").and_then(Value::as_str) else {
        return bad_arg("argument `source` required");
    };
    let dir = base_dir().join(&session);
    if let Err(e) = fs::create_dir_all(&dir) {
        return io_broken(format!("cannot create sandbox: {e}"));
    }
    let path = dir.join(&name);
    match fs::write(&path, source) {
        Ok(()) => Envelope::new(Verdict::Created, format!("wrote `{session}/{name}`"))
            .with_data(json!({ "path": path.display().to_string() })),
        Err(e) => io_broken(format!("cannot write: {e}")),
    }
}

/// `sandbox.list` — inventory one session, or every session.
pub fn list(args: &Value) -> Envelope {
    let target = match args.get("session").and_then(Value::as_str) {
        Some(s) => match safe_component(s) {
            Some(s) => base_dir().join(s),
            None => return bad_arg(format!("invalid session name: `{s}`")),
        },
        None => base_dir(),
    };
    let entries = match fs::read_dir(&target) {
        Ok(rd) => rd
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        Err(_) => Vec::new(),
    };
    Envelope::new(
        if entries.is_empty() {
            Verdict::Empty
        } else {
            Verdict::Pass
        },
        format!("{} entry(ies)", entries.len()),
    )
    .with_data(json!({ "path": target.display().to_string(), "entries": entries }))
}

/// `sandbox.clean` — purge one session, or the whole sandbox tree.
pub fn clean(args: &Value) -> Envelope {
    let target = match args.get("session").and_then(Value::as_str) {
        Some(s) => match safe_component(s) {
            Some(s) => base_dir().join(s),
            None => return bad_arg(format!("invalid session name: `{s}`")),
        },
        None => base_dir(),
    };
    match fs::remove_dir_all(&target) {
        Ok(()) => Envelope::new(Verdict::Deleted, format!("purged `{}`", target.display())),
        // A missing directory is already "clean" — report noop, not error.
        Err(e) if e.kind() == ErrorKind::NotFound => {
            Envelope::new(Verdict::Empty, "nothing to purge".to_string())
        }
        Err(e) => io_broken(format!("cannot purge: {e}")),
    }
}

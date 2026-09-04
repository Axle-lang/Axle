//! Stage 2 — back to a subprocess, and back to a PATH requirement.

use std::process::Command;

/// Puts `lld-link.exe` on the user's PATH as a requirement again.
pub fn link(out: &str) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new("lld-link.exe");
    cmd.arg(format!("/out:{out}"));
    cmd.output()
}

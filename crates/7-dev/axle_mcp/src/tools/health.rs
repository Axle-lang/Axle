//! Layer: L4 — Handlers.
//!
//! Toolchain honesty (the anti-scam family). `doctor` proves the compiler
//! is *functionally* sound by compiling a known-good snippet to IR;
//! `stdlib_freshness` catches the silent scam where an edited stdlib
//! `.axle` predates the running `axle-mcp` binary (which embeds the baked
//! bitcode).
//!
//! Freshness rides the shared, content-addressed detector
//! [`axle_stdlib_drift::source_drift`] — the same one `axle`'s startup guard
//! uses — so producer and consumer can never disagree, and a `git
//! checkout` / `touch` that rewrites mtimes without changing a byte does
//! not read as stale.
//!
//! Entry: `doctor` / `stdlib_freshness`.

use std::time::Duration;
use std::{process, thread};

use serde_json::{json, Value};

use axle_codegen::OptLevel;
use axle_stdlib_drift::fingerprint::SourceDrift;

use crate::compile::{compile_once, make_compiler};
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;

/// A canonical, always-valid program used as the compiler's self-test.
const CANARY: &str = "fn main() : void { }";

/// Command that rebuilds the embedded stdlib blobs into this binary.
/// Naming the package rather than the workspace keeps the suggestion to
/// the one binary the caller is running.
///
/// `--release` because the client launches `target/release/axle-mcp`: a
/// debug build refreshes a binary nobody runs, and the server then keeps
/// answering from a compiler older than the tree while looking healthy.
pub(super) const REBUILD_COMMAND: &str = "cargo build --release -p axle_mcp";

/// `axle_restart` — ask the server to exit so the MCP client relaunches it.
///
/// The server links `axle_codegen` / `axle_sema` **in-process**, so a
/// running instance is pinned to the compiler it was built with; a rebuilt
/// `axle-mcp` binary only takes effect on a fresh process. This tool closes
/// that gap without a manual session reload: rebuild first
/// ([`REBUILD_COMMAND`]), then call this. The response envelope is
/// written, then a detached thread exits the process a moment later; the
/// MCP client relaunches the (now-fresh) binary on the disconnect.
pub fn restart(_args: &Value) -> Envelope {
    // Exit *after* this call returns, so the protocol layer can serialise
    // and flush the response before stdout closes. The client sees a clean
    // disconnect and respawns the server per its launch config.
    thread::spawn(|| {
        thread::sleep(Duration::from_millis(400));
        process::exit(0);
    });
    Envelope::new(
        Verdict::Pass,
        "axle-mcp is exiting; the client relaunches the freshly built binary on reconnect"
            .to_string(),
    )
    .with_data(json!({
        "action": "restart",
        "note": format!("rebuild axle-mcp BEFORE calling this (`{REBUILD_COMMAND}`), else the relaunched server is byte-identical"),
    }))
}

/// `axle_doctor` — is the environment sound? Sema + codegen the canary,
/// fold in stdlib freshness, and return a single verdict.
pub fn doctor(_args: &Value) -> Envelope {
    let unit = match compile_once(CANARY, "<doctor>.axle") {
        Ok(u) => u,
        Err(fail) => {
            return Envelope::new(
                Verdict::Broken,
                "the compiler rejects the canary".to_string(),
            )
            .with_data(json!({ "sema": "fail", "codegen": "skip" }))
            .with_error(ErrorInfo::toolchain(
                "E_SEMA_BROKEN",
                fail.into_envelope().summary,
            ));
        }
    };
    if let Err(errors) = make_compiler("doctor", OptLevel::O0).compile_hir_to_ir_str(&unit.hir) {
        return Envelope::new(Verdict::Broken, "codegen fails on the canary".to_string())
            .with_data(json!({ "sema": "pass", "codegen": "fail" }))
            .with_error(ErrorInfo::toolchain(
                "E_CODEGEN_BROKEN",
                format!("{} codegen error(s) on a trivial program", errors.len()),
            ));
    }

    let drift = axle_stdlib_drift::source_drift();
    let stale = matches!(drift, SourceDrift::Stale { .. });
    let (verdict, summary) = if stale {
        (
            Verdict::Degraded,
            "compiler functional, but stdlib source is newer than the binary".to_string(),
        )
    } else {
        (Verdict::Pass, "environment healthy".to_string())
    };
    Envelope::new(verdict, summary).with_data(json!({
        "sema": "pass",
        "codegen": "pass",
        "stdlib": drift_tag(&drift),
    }))
}

/// `axle_stdlib_freshness` — do the stdlib sources on disk still match the
/// blobs baked into this binary? Content-addressed, so a mtime bump alone
/// never reports stale.
pub fn stdlib_freshness(_args: &Value) -> Envelope {
    match axle_stdlib_drift::source_drift() {
        SourceDrift::Unavailable => Envelope::new(
            Verdict::Empty,
            "stdlib source tree not found (running outside the repo)".to_string(),
        )
        .with_data(json!({ "stdlib": "unknown" })),
        SourceDrift::Fresh => Envelope::new(Verdict::Fresh, "stdlib up to date".to_string())
            .with_data(json!({ "stdlib": "fresh" })),
        SourceDrift::Stale { embedded, on_disk } => Envelope::new(
            Verdict::Stale,
            "stdlib sources changed since this binary was built".to_string(),
        )
        .with_data(json!({
            "stdlib": "stale",
            "embedded": embedded,
            "on_disk": on_disk,
            "rebuild_cmd": REBUILD_COMMAND,
        })),
    }
}

/// Condense a [`SourceDrift`] to the one-word tag the doctor payload carries.
fn drift_tag(drift: &SourceDrift) -> &'static str {
    match drift {
        SourceDrift::Unavailable => "unknown",
        SourceDrift::Fresh => "fresh",
        SourceDrift::Stale { .. } => "stale",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recipe builds the release binary the client launches, not the debug
    /// one nobody runs.
    #[test]
    fn test_rebuild_command_builds_the_release_binary() {
        assert_eq!(REBUILD_COMMAND, "cargo build --release -p axle_mcp");
    }
}

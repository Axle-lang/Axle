//! Layer: L4 — Handlers.
//!
//! Toolchain honesty (the anti-scam family). `doctor` proves the compiler
//! is *functionally* sound by compiling a known-good snippet to IR;
//! `stdlib_freshness` catches the silent scam where an edited stdlib
//! `.axle` predates the running `axle-mcp` binary (which embeds the baked
//! bitcode), by comparing source mtimes to the executable's mtime.
//!
//! Entry: `doctor` / `stdlib_freshness`.

use crate::compile::{compile_once, make_compiler};
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use axle_codegen::OptLevel;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A canonical, always-valid program used as the compiler's self-test.
const CANARY: &str = "fn main() : void { }";

/// `axle_restart` — ask the server to exit so the MCP client relaunches it.
///
/// The server links `axle_codegen` / `axle_sema` **in-process**, so a
/// running instance is pinned to the compiler it was built with; a rebuilt
/// `axle-mcp` binary only takes effect on a fresh process. This tool closes
/// that gap without a manual session reload: rebuild first
/// (`cargo build -p axle_mcp`), then call this. The response envelope is
/// written, then a detached thread exits the process a moment later; the
/// MCP client relaunches the (now-fresh) binary on the disconnect.
pub fn restart(_args: &Value) -> Envelope {
    // Exit *after* this call returns, so the protocol layer can serialise
    // and flush the response before stdout closes. The client sees a clean
    // disconnect and respawns the server per its launch config.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(400));
        std::process::exit(0);
    });
    Envelope::new(
        Verdict::Pass,
        "axle-mcp is exiting; the client relaunches the freshly built binary on reconnect"
            .to_string(),
    )
    .with_data(json!({
        "action": "restart",
        "note": "rebuild axle-mcp BEFORE calling this, else the relaunched server is byte-identical",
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

    let freshness = freshness_state();
    let stale = matches!(freshness, Freshness::Stale(_));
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
        "stdlib": freshness.tag(),
    }))
}

/// `axle_stdlib_freshness` — are any stdlib sources newer than this binary?
pub fn stdlib_freshness(_args: &Value) -> Envelope {
    match freshness_state() {
        Freshness::Unknown => Envelope::new(
            Verdict::Empty,
            "stdlib source tree not found (running outside the repo)".to_string(),
        )
        .with_data(json!({ "stdlib": "unknown" })),
        Freshness::Fresh => Envelope::new(Verdict::Fresh, "stdlib up to date".to_string())
            .with_data(json!({ "stdlib": "fresh", "drifted": [] })),
        Freshness::Stale(drifted) => Envelope::new(
            Verdict::Stale,
            format!("{} stdlib source(s) changed since the build", drifted.len()),
        )
        .with_data(json!({
            "stdlib": "stale",
            "drifted": drifted,
            "rebuild_cmd": "cargo build -p axle_mcp",
        })),
    }
}

/// Freshness of the embedded stdlib relative to the on-disk sources.
enum Freshness {
    /// No stdlib source tree found (running outside the repo).
    Unknown,
    /// Every stdlib source predates this binary.
    Fresh,
    /// These stdlib sources are newer than the binary.
    Stale(Vec<String>),
}

impl Freshness {
    fn tag(&self) -> &'static str {
        match self {
            Freshness::Unknown => "unknown",
            Freshness::Fresh => "fresh",
            Freshness::Stale(_) => "stale",
        }
    }
}

/// Locate `crates/5-stdlib/axle_stdlib/axle` by walking up from the working dir.
fn find_stdlib_dir() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let candidate = dir.join("crates").join("axle_stdlib").join("axle");
        if candidate.is_dir() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Collect `*.axle` files under `dir`, relative to it, whose mtime exceeds
/// `reference` (the binary's mtime).
fn collect_drifted(dir: &Path, reference: SystemTime) -> Vec<String> {
    let mut drifted = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "axle") {
                if let Some(m) = mtime(&path) {
                    if m > reference {
                        let rel = path.strip_prefix(dir).unwrap_or(&path);
                        drifted.push(rel.display().to_string());
                    }
                }
            }
        }
    }
    drifted.sort();
    drifted
}

fn freshness_state() -> Freshness {
    let Some(dir) = find_stdlib_dir() else {
        return Freshness::Unknown;
    };
    let exe_mtime = match std::env::current_exe().ok().and_then(|p| mtime(&p)) {
        Some(t) => t,
        None => return Freshness::Unknown,
    };
    let drifted = collect_drifted(&dir, exe_mtime);
    if drifted.is_empty() {
        Freshness::Fresh
    } else {
        Freshness::Stale(drifted)
    }
}

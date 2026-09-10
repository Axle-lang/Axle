//! Best-effort host / toolchain snapshot embedded in JSON reports.

use std::env::consts;
use std::process::Command;
use std::time::{self, SystemTime};
use std::{path, thread};

use serde::Serialize;

use crate::consts::{BIN_CLANG, BIN_RUSTC, FLAG_VERSION};
use crate::lang::probe_compiler;

/// Snapshot of the runtime environment at the moment the report was produced.
/// All fields fall back to `"unknown"` (or `None`) when probing fails — never
/// errors, never panics.
#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub axle_version: String,
    pub host_os: String,
    pub host_arch: String,
    pub cpu_count: u32,
    pub timestamp_unix: u64,
    pub tools: ToolVersions,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolVersions {
    pub clang: Option<String>,
    pub rustc: Option<String>,
}

impl Snapshot {
    pub fn capture(axle_version: &str) -> Self {
        Self {
            axle_version: axle_version.to_string(),
            host_os: consts::OS.to_string(),
            host_arch: consts::ARCH.to_string(),
            cpu_count: thread::available_parallelism()
                .map(|n| n.get() as u32)
                .unwrap_or(0),
            timestamp_unix: SystemTime::now()
                .duration_since(time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            tools: ToolVersions {
                clang: probe_compiler(BIN_CLANG),
                rustc: probe_compiler(BIN_RUSTC),
            },
        }
    }
}

/// Probe `axle --version` from the binary path used to spawn child compiles.
/// Falls back to the crate package version if probing fails.
pub fn probe_axle_version(axle_bin: &path::Path) -> String {
    if let Ok(output) = Command::new(axle_bin).arg(FLAG_VERSION).output() {
        if output.status.success() {
            let s = String::from_utf8_lossy(&output.stdout);
            if let Some(line) = s.lines().next() {
                return line.trim().to_string();
            }
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

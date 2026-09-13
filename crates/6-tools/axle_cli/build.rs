//! Captures build-time provenance so `axle --version` can distinguish
//! a clean release build from a local dev build.
//!
//! Release builds (CI sets `AXLE_RELEASE_BUILD=1` when the pipeline
//! comes from a `v*.*.*` tag) print the bare `CARGO_PKG_VERSION` —
//! e.g. `axle 0.1.0`.
//!
//! Dev builds append a short git SHA and a `-dev` marker — e.g.
//! `axle 0.1.0-dev (a1b2c3d)`. When `git` is unavailable or the
//! workspace isn't a repository (sources extracted from a tarball,
//! docker build context, …) the SHA falls back to `unknown`.

use std::env;
use std::process::Command;

fn main() {
    // Re-run when the git HEAD moves or the release-build flag flips.
    // `cargo:rerun-if-env-changed` keeps the cache warm — re-runs only
    // fire on actual change.
    println!("cargo:rerun-if-env-changed=AXLE_RELEASE_BUILD");
    println!("cargo:rerun-if-changed=../../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../../.git/refs");

    let pkg_version = env!("CARGO_PKG_VERSION");
    let is_release = env::var("AXLE_RELEASE_BUILD")
        .map(|v| v == "1" || v == "true")
        .unwrap_or(false);

    // clap prepends the binary name itself when printing `--version`,
    // so the string here is just the version, no `axle ` prefix.
    let version_string = if is_release {
        pkg_version.to_string()
    } else {
        let sha = git_short_sha().unwrap_or_else(|| "unknown".to_string());
        format!("{pkg_version}-dev ({sha})")
    };

    println!("cargo:rustc-env=AXLE_VERSION_STRING={version_string}");
}

fn git_short_sha() -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

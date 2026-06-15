//! Message factories for [`super::BenchError`] payloads.
//!
//! Centralised here so every diagnostic string lives in one place;
//! the rule in `CLAUDE.md` ("Error messages live in their canonical
//! home — no local duplication") applies verbatim.
//!
//! Factory functions return `String` (not `&'static str`) so they
//! compose with thiserror's existing `String` payloads without an
//! allocation churn at the call site.

// A few factories only fire from a `#[cfg(...)]`-gated path
// (e.g. `perf_folder_failed` on Linux, `blondie_*` on Windows).
// The `unused` lint would otherwise flag the platform-mismatched
// half on every build.
#![allow(dead_code)]

use std::fmt::Write as _;

// ── Generic ────────────────────────────────────────────────────────

pub(crate) fn empty_sample_vector() -> String {
    "empty sample vector".to_string()
}

pub(crate) fn empty_compile_command() -> String {
    "empty compile command".to_string()
}

pub(crate) fn runs_must_be_positive() -> String {
    "--runs must be >= 1".to_string()
}

pub(crate) fn no_opt_levels() -> String {
    "no opt levels to bench (empty opt_levels)".to_string()
}

pub(crate) fn compare_axle_rejected() -> String {
    "axle (the baseline is always measured — pass only cpp/rust)".to_string()
}

pub(crate) fn native_received_axle() -> String {
    "bench_native received Lang::Axle (Axle routes through bench_axle)".to_string()
}

pub(crate) fn axle_input_not_utf8() -> String {
    "axle input not utf-8".to_string()
}

// ── JSON / serialization ──────────────────────────────────────────

pub(crate) fn json_serialize_failed(e: serde_json::Error) -> String {
    format!("json serialize failed: {}", e)
}

// ── Profiler — Linux perf ─────────────────────────────────────────

pub(crate) fn perf_not_in_path() -> String {
    "`perf` is not in PATH (install `linux-tools-generic` on Debian/Ubuntu)".to_string()
}

pub(crate) fn perf_record_failed(stderr: &str) -> String {
    format!("`perf record` failed: {}", stderr.trim())
}

pub(crate) fn perf_script_failed(stderr: &str) -> String {
    format!("`perf script` failed: {}", stderr.trim())
}

pub(crate) fn no_samples_too_short() -> String {
    "no samples collected — try a longer-running program".to_string()
}

pub(crate) fn no_stacks_after_folding() -> String {
    "no stacks survived folding — try increasing program runtime".to_string()
}

// ── Profiler — Windows blondie / ETW ──────────────────────────────

pub(crate) fn blondie_etw_failed(err: impl std::fmt::Debug) -> String {
    format!(
        "blondie ETW session failed (run from an Administrator shell): {:?}",
        err
    )
}

pub(crate) fn blondie_dtrace_dump_failed(err: impl std::fmt::Debug) -> String {
    format!("blondie dtrace dump: {:?}", err)
}

// ── Profiler — unsupported platform ───────────────────────────────

pub(crate) fn profiler_unsupported_platform() -> String {
    "`axle profile` currently supports Linux (perf) and Windows (ETW) — \
     macOS support is not yet implemented"
        .to_string()
}

// ── Inferno — flamegraph rendering ────────────────────────────────

pub(crate) fn perf_folder_failed(e: impl std::fmt::Display) -> String {
    format!("perf-folder: {}", e)
}

pub(crate) fn dtrace_folder_failed(e: impl std::fmt::Display) -> String {
    format!("dtrace-folder: {}", e)
}

pub(crate) fn inferno_failed(e: impl std::fmt::Display) -> String {
    format!("inferno: {}", e)
}

// ── Variant warnings (downgraded errors) ──────────────────────────

pub(crate) fn variant_compiler_missing(name: &str) -> String {
    format!("{} not found in PATH — skipping comparison", name)
}

pub(crate) fn variant_source_missing(lang: &str, path: &str) -> String {
    format!("{} comparison source missing: {}", lang, path)
}

pub(crate) fn variant_skipped(lang: &str, opt_level: u8, err: impl std::fmt::Display) -> String {
    let mut s = String::new();
    let _ = write!(s, "{} -O{} skipped: {}", lang, opt_level, err);
    s
}

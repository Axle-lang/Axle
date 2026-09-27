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

use std::fmt::{Debug, Display, Write as _};

use crate::pin::Pinned;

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

/// The kernel will not let an unprivileged process sample.
///
/// One line with the command that changes it, rather than perf's own
/// multi-paragraph advice: the reader wants the fix, and the setting has one.
pub(crate) fn perf_paranoid_too_high(level: i32, max: i32, path: &str) -> String {
    format!(
        "the kernel refuses unprivileged sampling ({path} is {level}, needs {max} or less) \
         — run `sudo sysctl kernel.perf_event_paranoid={max}` to allow it for this session"
    )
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

pub(crate) fn blondie_etw_failed(err: impl Debug) -> String {
    format!(
        "blondie ETW session failed (run from an Administrator shell): {:?}",
        err
    )
}

pub(crate) fn blondie_dtrace_dump_failed(err: impl Debug) -> String {
    format!("blondie dtrace dump: {:?}", err)
}

// ── Profiler — unsupported platform ───────────────────────────────

pub(crate) fn profiler_unsupported_platform() -> String {
    "`axle profile` currently supports Linux (perf) and Windows (ETW) — \
     macOS support is not yet implemented"
        .to_string()
}

// ── Inferno — flamegraph rendering ────────────────────────────────

pub(crate) fn perf_folder_failed(e: impl Display) -> String {
    format!("perf-folder: {}", e)
}

pub(crate) fn dtrace_folder_failed(e: impl Display) -> String {
    format!("dtrace-folder: {}", e)
}

pub(crate) fn inferno_failed(e: impl Display) -> String {
    format!("inferno: {}", e)
}

// ── Variant warnings (downgraded errors) ──────────────────────────

pub(crate) fn variant_compiler_missing(name: &str) -> String {
    format!("{} not found in PATH — skipping comparison", name)
}

pub(crate) fn variant_source_missing(lang: &str, path: &str) -> String {
    format!("{} comparison source missing: {}", lang, path)
}

pub(crate) fn variant_skipped(lang: &str, opt_level: u8, err: impl Display) -> String {
    let mut s = String::new();
    let _ = write!(s, "{} -O{} skipped: {}", lang, opt_level, err);
    s
}

// ── Pinning ───────────────────────────────────────────────────────

/// `--pin` applied only one of its two halves — or neither — on this host.
pub(crate) fn pin_partial(pinned: Pinned) -> String {
    let state = |held: bool| if held { "applied" } else { "not applied" };
    format!(
        "--pin: core affinity {}, raised priority {}",
        state(pinned.affinity),
        state(pinned.priority)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Generic — fixed-text factories ──────────────────────────────
    //
    // Each of these has no runtime input, so the wording IS the
    // contract: a caller matching on the string (or a human reading the
    // CLI output) depends on the exact spelling, not "some non-empty
    // message".

    #[test]
    fn test_empty_sample_vector_exact_text() {
        assert_eq!(empty_sample_vector(), "empty sample vector");
    }

    #[test]
    fn test_empty_compile_command_exact_text() {
        assert_eq!(empty_compile_command(), "empty compile command");
    }

    #[test]
    fn test_runs_must_be_positive_exact_text() {
        assert_eq!(runs_must_be_positive(), "--runs must be >= 1");
    }

    #[test]
    fn test_no_opt_levels_exact_text() {
        assert_eq!(no_opt_levels(), "no opt levels to bench (empty opt_levels)");
    }

    #[test]
    fn test_compare_axle_rejected_exact_text() {
        assert_eq!(
            compare_axle_rejected(),
            "axle (the baseline is always measured — pass only cpp/rust)"
        );
    }

    #[test]
    fn test_native_received_axle_exact_text() {
        assert_eq!(
            native_received_axle(),
            "bench_native received Lang::Axle (Axle routes through bench_axle)"
        );
    }

    #[test]
    fn test_axle_input_not_utf8_exact_text() {
        assert_eq!(axle_input_not_utf8(), "axle input not utf-8");
    }

    #[test]
    fn test_no_samples_too_short_exact_text() {
        assert_eq!(
            no_samples_too_short(),
            "no samples collected — try a longer-running program"
        );
    }

    #[test]
    fn test_no_stacks_after_folding_exact_text() {
        assert_eq!(
            no_stacks_after_folding(),
            "no stacks survived folding — try increasing program runtime"
        );
    }

    #[test]
    fn test_perf_not_in_path_exact_text() {
        assert_eq!(
            perf_not_in_path(),
            "`perf` is not in PATH (install `linux-tools-generic` on Debian/Ubuntu)"
        );
    }

    #[test]
    fn test_profiler_unsupported_platform_exact_text() {
        assert_eq!(
            profiler_unsupported_platform(),
            "`axle profile` currently supports Linux (perf) and Windows (ETW) — \
             macOS support is not yet implemented"
        );
    }

    /// Every fixed-text (no-argument) factory must be pairwise distinct —
    /// two identical strings behind different factory names is either a
    /// copy-paste bug or a redundant factory (CONV-008 SSOT).
    #[test]
    fn test_fixed_text_factories_are_pairwise_distinct() {
        let texts = [
            empty_sample_vector(),
            empty_compile_command(),
            runs_must_be_positive(),
            no_opt_levels(),
            compare_axle_rejected(),
            native_received_axle(),
            axle_input_not_utf8(),
            no_samples_too_short(),
            no_stacks_after_folding(),
            perf_not_in_path(),
            profiler_unsupported_platform(),
        ];
        for (i, a) in texts.iter().enumerate() {
            for (j, b) in texts.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "factories at index {i} and {j} collide: {a:?}");
                }
            }
        }
    }

    // ── Parameterised factories — interpolation must land verbatim ─────

    #[test]
    fn test_json_serialize_failed_embeds_source_error_text() {
        let source_err = serde_json::from_str::<i32>("not json").unwrap_err();
        let msg = json_serialize_failed(source_err);
        assert!(msg.starts_with("json serialize failed: "));
        assert!(
            msg.len() > "json serialize failed: ".len(),
            "the source error's own message must be appended"
        );
    }

    #[test]
    fn test_perf_record_failed_exact_text() {
        assert_eq!(perf_record_failed("boom"), "`perf record` failed: boom");
    }

    /// Anti-regression: the stderr payload is `.trim()`med — a trailing
    /// newline (the normal shape of captured subprocess stderr) must not
    /// leak into the rendered message.
    #[test]
    fn test_perf_record_failed_trims_surrounding_whitespace() {
        assert_eq!(
            perf_record_failed("  boom \n"),
            "`perf record` failed: boom"
        );
    }

    #[test]
    fn test_perf_script_failed_trims_surrounding_whitespace() {
        assert_eq!(
            perf_script_failed("\nno symbols\n"),
            "`perf script` failed: no symbols"
        );
    }

    #[test]
    fn test_blondie_etw_failed_exact_text() {
        assert_eq!(
            blondie_etw_failed("access denied"),
            "blondie ETW session failed (run from an Administrator shell): \"access denied\""
        );
    }

    #[test]
    fn test_blondie_dtrace_dump_failed_exact_text() {
        assert_eq!(
            blondie_dtrace_dump_failed("bad dump"),
            "blondie dtrace dump: \"bad dump\""
        );
    }

    #[test]
    fn test_perf_folder_failed_exact_text() {
        assert_eq!(
            perf_folder_failed("parse error"),
            "perf-folder: parse error"
        );
    }

    #[test]
    fn test_dtrace_folder_failed_exact_text() {
        assert_eq!(
            dtrace_folder_failed("parse error"),
            "dtrace-folder: parse error"
        );
    }

    #[test]
    fn test_inferno_failed_exact_text() {
        assert_eq!(inferno_failed("render error"), "inferno: render error");
    }

    #[test]
    fn test_variant_compiler_missing_exact_text() {
        assert_eq!(
            variant_compiler_missing("g++"),
            "g++ not found in PATH — skipping comparison"
        );
    }

    #[test]
    fn test_variant_source_missing_exact_text() {
        assert_eq!(
            variant_source_missing("cpp", "bench/foo.cpp"),
            "cpp comparison source missing: bench/foo.cpp"
        );
    }

    #[test]
    fn test_variant_skipped_exact_text() {
        assert_eq!(
            variant_skipped("rust", 3, "timeout"),
            "rust -O3 skipped: timeout"
        );
    }

    /// Anti-regression for the `write!` + discard-`Result` shape in
    /// `variant_skipped`: proves the buffer isn't silently left empty
    /// when `write!` is (in practice, infallibly) exercised.
    #[test]
    fn test_variant_skipped_is_never_empty() {
        assert!(!variant_skipped("cpp", 0, "x").is_empty());
    }
}

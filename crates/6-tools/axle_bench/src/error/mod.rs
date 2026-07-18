//! Error type for the benchmarking and profiling pipeline.
//!
//! - [`BenchError`] — the typed enum surfaced through every public
//!   API in this crate.
//! - [`msg`] — message factories. Every diagnostic string the
//!   pipeline ever emits is constructed by a function in that
//!   sub-module so the wording lives in exactly one place
//!   (CLAUDE.md rule on canonical home for error messages).

pub(crate) mod msg;

use std::io;

/// All failures surfaced by `axle_bench`. Every variant carries the
/// information required to render a useful diagnostic on stderr without
/// re-reading any file.
#[derive(Debug, thiserror::Error)]
pub enum BenchError {
    /// A compile step (axle / clang++ / rustc) exited non-zero.
    #[error("compilation failed for {lang} (exit {code}): {stderr}")]
    CompileFailed {
        lang: String,
        code: i32,
        stderr: String,
    },

    /// The compiled binary crashed or returned non-zero during a run.
    #[error("execution failed for {lang} (exit {code}): {stderr}")]
    ExecFailed {
        lang: String,
        code: i32,
        stderr: String,
    },

    /// I/O failure while reading source / writing temp / spawning a child.
    #[error("io: {0}")]
    Io(#[from] io::Error),

    /// `--compare cpp` was requested but the sibling `<stem>.cpp` is absent.
    #[error("comparison source missing for {lang}: {path}")]
    MissingComparisonSource { lang: String, path: String },

    /// A required external compiler (clang++ / rustc) is not in PATH.
    #[error("compiler not found in PATH: {0}")]
    CompilerNotFound(String),

    /// `axle profile` invoked on a platform without the required sampler.
    #[error("profiler unavailable on this platform: {0}")]
    ProfilerUnavailable(String),

    /// Internal — `Stats::from_samples` was called with an empty vector.
    #[error("no samples collected: {0}")]
    NoSamples(String),

    /// Unrecognised language name in `--compare` (only `cpp,rust` are valid).
    #[error("unknown language in --compare: `{0}` (expected: cpp, rust)")]
    UnknownLang(String),

    /// Inferno rejected the perf-script output while building the SVG.
    #[error("flamegraph generation failed: {0}")]
    FlamegraphFailed(String),

    /// Internal routing bug — a step was handed a value its contract
    /// excludes (e.g. the native-compiler path receiving `Lang::Axle`).
    #[error("internal: {0}")]
    Internal(String),
}

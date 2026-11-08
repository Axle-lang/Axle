//! Centralised string constants — language names, compiler binaries,
//! CLI flags, env-var keys, scratch filenames.
//!
//! Replaces ad-hoc literals scattered across `compare.rs`, `runner.rs`,
//! `profile.rs`, `meta.rs` and `report.rs`. Add new constants here
//! before sprinkling another raw string in the codebase.

// A handful of constants are only consumed from a `#[cfg(...)]`-gated
// path (`PERF_*` on Linux, `ENV_NT_SYMBOL_PATH` etc. on Windows). The
// `unused` lint would otherwise flag the platform-mismatched half on
// every build. Allowing dead_code here keeps the catalogue complete.
#![allow(dead_code)]

// ── Language identifiers (also serialised in JSON reports) ────────

pub(crate) const LANG_AXLE: &str = "axle";
pub(crate) const LANG_CPP: &str = "cpp";
pub(crate) const LANG_RUST: &str = "rust";
/// The label of the Axle input built by the `--baseline` compiler.
pub(crate) const LANG_BASELINE: &str = "base";

/// Aliases the CLI's `--compare` parser accepts, normalised to
/// lower-case before matching.
pub(crate) const LANG_ALIASES_CPP: &[&str] = &["cpp", "c++", "cxx"];
pub(crate) const LANG_ALIASES_RUST: &[&str] = &["rust", "rs"];

// ── Source file extensions ────────────────────────────────────────

pub(crate) const EXT_AXLE: &str = "axle";
pub(crate) const EXT_CPP: &str = "cpp";
pub(crate) const EXT_RUST: &str = "rs";

// ── External compilers ────────────────────────────────────────────

pub(crate) const BIN_CLANG: &str = "clang++";
pub(crate) const BIN_RUSTC: &str = "rustc";

// ── External tools ────────────────────────────────────────────────

pub(crate) const BIN_PERF: &str = "perf";

// ── Common CLI flags ──────────────────────────────────────────────

pub(crate) const FLAG_VERSION: &str = "--version";
pub(crate) const FLAG_OUTPUT_SHORT: &str = "-o";
pub(crate) const FLAG_OPT_SHORT: &str = "-O";
pub(crate) const FLAG_TARGET_CPU: &str = "--target-cpu";

// ── Axle CLI ──────────────────────────────────────────────────────

pub(crate) const AXLE_SUBCMD_BUILD: &str = "build";

// ── clang++ flags ─────────────────────────────────────────────────

pub(crate) const CPP_STD_FLAG: &str = "-std=c++20";
pub(crate) const CPP_MARCH_NATIVE: &str = "-march=native";

// ── rustc flags ───────────────────────────────────────────────────

pub(crate) const RUST_EDITION_FLAG: &str = "--edition=2021";
pub(crate) const RUST_OPT_C: &str = "-C";
pub(crate) const RUST_TARGET_CPU_NATIVE: &str = "target-cpu=native";
/// Prefix used to format `--C opt-level=N` rustc flag and the
/// matching `cmd.contains("opt-level=N")` test assertions.
pub(crate) const RUST_OPT_LEVEL_PREFIX: &str = "opt-level=";

// ── perf flags ────────────────────────────────────────────────────

pub(crate) const PERF_SUBCMD_RECORD: &str = "record";
pub(crate) const PERF_SUBCMD_SCRIPT: &str = "script";
pub(crate) const PERF_FLAG_FREQUENCY: &str = "-F";
pub(crate) const PERF_FLAG_CALLGRAPH_ON: &str = "-g";
pub(crate) const PERF_FLAG_CALLGRAPH_KIND: &str = "--call-graph";
pub(crate) const PERF_CALLGRAPH_DWARF: &str = "dwarf";
pub(crate) const PERF_FLAG_INPUT: &str = "-i";
pub(crate) const PERF_ARGV_SEP: &str = "--";
pub(crate) const PERF_DATA_FILENAME: &str = "perf.data";

// ── Scratch file names ────────────────────────────────────────────

/// The hidden `axle build` flag that asks for the profiler's hooks.
pub(crate) const FLAG_PROFILE_HOOKS: &str = "--profile-hooks";

/// The `axle build` flag that turns features on in the root crate.
pub(crate) const FLAG_FEATURES: &str = "--features";

/// What the report names as the backend, when the hooks are the profiler.
pub(crate) const INSTRUMENTED_BACKEND: &str = "compiler instrumentation";

/// Extension of the function table the build writes beside its artefact.
pub(crate) const PROFILE_MAP_EXTENSION: &str = "axlemap";

pub(crate) const PROFILED_BIN_NAME: &str = "profiled_bin";
pub(crate) const PROFILED_BIN_NAME_WIN: &str = "profiled_bin.exe";
pub(crate) const BENCH_BIN_SUFFIX_UNIX: &str = "_bench";
pub(crate) const BENCH_BIN_SUFFIX_WIN: &str = "_bench.exe";
/// Stem-vs-opt separator for the per-variant scratch binary name
/// (`{lang}_O{opt}`). Centralised so the runner and any future
/// consumer agree on the layout.
pub(crate) const BENCH_BIN_OPT_SEP: &str = "_O";

// ── Env vars ──────────────────────────────────────────────────────

pub(crate) const ENV_AXLE_DEBUG_INFO: &str = "AXLE_DEBUG_INFO";
pub(crate) const ENV_NT_SYMBOL_PATH: &str = "_NT_SYMBOL_PATH";
pub(crate) const ENV_LOCALAPPDATA: &str = "LOCALAPPDATA";
/// Truthy value the `axle build` linker checks when deciding
/// whether to emit a sidecar PDB — see
/// `axle_codegen::binary::linker::argv`.
pub(crate) const ENV_TRUTHY: &str = "1";

// ── Symbol-server cache layout (Windows blondie) ──────────────────

pub(crate) const SYMSRV_CACHE_DIR_AXLE: &str = "axle";
pub(crate) const SYMSRV_CACHE_DIR_SYMBOLS: &str = "symbols";
/// `srv*<cache>*<url>` is the standard `_NT_SYMBOL_PATH` shape.
pub(crate) const SYMSRV_URL: &str = "https://msdl.microsoft.com/download/symbols";

// ── Flamegraph SVG title ──────────────────────────────────────────

pub(crate) const FLAMEGRAPH_TITLE: &str = "axle profile";

// ── Schema versions ───────────────────────────────────────────────

/// JSON `schema_version` field for `BenchReport` / `ProfileReport`.
/// Bump when the public payload shape changes in an
/// externally-visible way.
pub(crate) const SCHEMA_VERSION: u32 = 2;

// ── Report formatting ─────────────────────────────────────────────

pub(crate) const REPORT_TITLE: &str = "axle bench";
pub(crate) const WARNING_PREFIX: &str = "warning:";
pub(crate) const NA_PLACEHOLDER: &str = "    n/a";
/// Unit suffix for milliseconds, used by the user/system column
/// formatter (`{:>7.2}ms`).
pub(crate) const MS_UNIT_SUFFIX: &str = "ms";
pub(crate) const COL_LANG: &str = "lang";
pub(crate) const COL_OPT: &str = "opt";
pub(crate) const COL_COMPILE: &str = "compile (ms)";
pub(crate) const COL_EXEC: &str = "exec (ms)";
pub(crate) const COL_USER: &str = "user";
pub(crate) const COL_SYSTEM: &str = "system";
pub(crate) const COL_MAX_RAM: &str = "max ram";
pub(crate) const COL_SIZE: &str = "size (B)";
/// Between the two sides of a `--baseline` verdict line.
pub(crate) const VERSUS: &str = "vs";
/// Names the interval on a `--baseline` verdict line.
pub(crate) const CI_LABEL: &str = "95% CI";
/// A `--baseline` verdict whose interval contains 1.
pub(crate) const NOT_SIGNIFICANT: &str = "not significant";
pub(crate) const OUTPUTS_DIVERGED_BANNER: &str =
    "variants produced different stdout — see JSON report";

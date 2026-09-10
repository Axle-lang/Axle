//! Orchestration of `axle bench`: compile + warmup + measure for the
//! Axle variant and any requested cross-language comparisons.
//!
//! The runner deliberately invokes `axle build` (the binary that hosts
//! this library) as a subprocess instead of re-implementing the
//! compilation pipeline. This keeps a single source of truth for what
//! "compiling an Axle file" means — including link-time behaviour and
//! diagnostics.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use crate::consts::{
    BENCH_BIN_OPT_SEP, BENCH_BIN_SUFFIX_UNIX, BENCH_BIN_SUFFIX_WIN, BIN_CLANG, BIN_RUSTC,
    LANG_AXLE, SCHEMA_VERSION,
};
use crate::error::{msg, BenchError};
use crate::lang::{
    build_axle_build_command, build_cpp_command, build_rust_command, probe_compiler, Lang,
};
use crate::meta::{probe_axle_version, Snapshot};
use crate::process::{time_command, RunOutcome};
use crate::report::{make_lang_report, BenchReport, LangReport};
use crate::stats::Stats;

/// Inputs for `run_benchmark`. The lifetime parameter ties the caller's
/// path slice to the spec without forcing an allocation.
#[derive(Debug, Clone)]
pub struct BenchSpec<'a> {
    pub input: &'a Path,
    pub axle_bin: &'a Path,
    /// Opt levels to sweep, one variant per `(lang, level)`. The CLI
    /// passes a single value when `-O <N>` is set, and the full
    /// `[0, 1, 2, 3]` range otherwise. Out-of-range values are
    /// clamped to `3` by the per-language compile-command builders.
    pub opt_levels: Vec<u8>,
    pub runs: u32,
    pub warmup: u32,
    pub compare: Vec<Lang>,
    /// When `Some`, the measurement loop is calibrated from the warmup
    /// timings so that the total wall-clock spent measuring is *at
    /// least* this many seconds **per (lang, opt) variant**. `runs`
    /// becomes the floor (the loop never undershoots it). The cap
    /// [`MAX_AUTO_RUNS`] guards against runaway counts on
    /// sub-microsecond programs.
    pub min_seconds: Option<f64>,
}

/// Hard ceiling on auto-derived run counts. Even a 1 µs program would
/// otherwise demand 30 million runs at `--min-seconds 30` — that is
/// excessive for a wall-clock budget the user expressed in seconds.
pub const MAX_AUTO_RUNS: u32 = 5000;

/// Live progress signals emitted during a benchmark run. The CLI uses
/// them to stream rows to the terminal as each variant finishes
/// instead of waiting for the whole sweep to complete.
#[derive(Debug)]
pub enum BenchEvent<'a> {
    /// A variant is about to start (compile + warmup + measure).
    VariantStarted { lang: Lang, opt_level: u8 },
    /// A variant has produced its [`LangReport`].
    VariantFinished(&'a LangReport),
    /// A variant was skipped (compiler / source missing, compile or
    /// runtime error in a comparison source). The bench continues.
    VariantSkipped { lang: Lang, reason: String },
}

/// Runs the full benchmark: one variant per `(lang, opt_level)` pair,
/// for Axle plus any requested `--compare` languages. Buffered: equivalent
/// to [`run_benchmark_with_progress`] with a no-op event sink.
pub fn run_benchmark(spec: BenchSpec<'_>) -> Result<BenchReport, BenchError> {
    run_benchmark_with_progress(spec, |_| {})
}

/// Same as [`run_benchmark`] but invokes `on_event` as each variant
/// starts, finishes, or is skipped. Used by the CLI to stream rows to
/// the terminal as soon as they are ready.
pub fn run_benchmark_with_progress<F>(
    spec: BenchSpec<'_>,
    mut on_event: F,
) -> Result<BenchReport, BenchError>
where
    F: FnMut(BenchEvent<'_>),
{
    if spec.runs == 0 {
        return Err(BenchError::NoSamples(msg::runs_must_be_positive()));
    }
    if spec.opt_levels.is_empty() {
        return Err(BenchError::NoSamples(msg::no_opt_levels()));
    }

    let tmp = TempDir::new()?;
    let mut warnings: Vec<String> = Vec::new();
    let mut variants: Vec<LangReport> = Vec::new();

    // Axle baseline runs at every requested opt level.
    for &opt in &spec.opt_levels {
        on_event(BenchEvent::VariantStarted {
            lang: Lang::Axle,
            opt_level: opt,
        });
        let report = bench_axle(&spec, tmp.path(), opt)?;
        on_event(BenchEvent::VariantFinished(&report));
        variants.push(report);
    }

    // Comparison languages are best-effort — any failure that is
    // **localised** to one variant (missing compiler, missing source,
    // compile / runtime error in that source) downgrades to a warning
    // and the rest of the bench continues. Genuine I/O failures still
    // bubble up.
    for lang in &spec.compare {
        match lang {
            Lang::Axle => continue,
            Lang::Cpp | Lang::Rust => {
                for &opt in &spec.opt_levels {
                    on_event(BenchEvent::VariantStarted {
                        lang: *lang,
                        opt_level: opt,
                    });
                    match bench_native(*lang, &spec, tmp.path(), opt) {
                        Ok(report) => {
                            on_event(BenchEvent::VariantFinished(&report));
                            variants.push(report);
                        }
                        Err(BenchError::CompilerNotFound(name)) => {
                            let warning = msg::variant_compiler_missing(&name);
                            on_event(BenchEvent::VariantSkipped {
                                lang: *lang,
                                reason: warning.clone(),
                            });
                            warnings.push(warning);
                            // No point retrying every opt level when
                            // the toolchain is plain absent.
                            break;
                        }
                        Err(BenchError::MissingComparisonSource { lang: lname, path }) => {
                            let warning = msg::variant_source_missing(&lname, &path);
                            on_event(BenchEvent::VariantSkipped {
                                lang: *lang,
                                reason: warning.clone(),
                            });
                            warnings.push(warning);
                            break;
                        }
                        Err(e @ BenchError::CompileFailed { .. })
                        | Err(e @ BenchError::ExecFailed { .. }) => {
                            let warning = msg::variant_skipped(lang.as_str(), opt, &e);
                            on_event(BenchEvent::VariantSkipped {
                                lang: *lang,
                                reason: warning.clone(),
                            });
                            warnings.push(warning);
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
        }
    }

    let outputs_match = all_outputs_match(&variants);
    let meta = Snapshot::capture(&probe_axle_version(spec.axle_bin));

    Ok(BenchReport {
        schema_version: SCHEMA_VERSION,
        input: spec.input.display().to_string(),
        variants,
        outputs_match,
        warnings,
        meta,
    })
}

fn bench_axle(spec: &BenchSpec<'_>, tmp: &Path, opt_level: u8) -> Result<LangReport, BenchError> {
    let bin_path = bin_path_for(tmp, &variant_stem(LANG_AXLE, opt_level));
    let compile_cmd = build_axle_build_command(spec.axle_bin, spec.input, &bin_path, opt_level);

    let compile = measure_compile(&compile_cmd, LANG_AXLE, spec)?;
    let (exec, first_stdout) = measure_exec(&bin_path, LANG_AXLE, spec)?;
    let size = fs::metadata(&bin_path).map(|m| m.len()).unwrap_or(0);

    Ok(make_lang_report(
        Lang::Axle,
        opt_level,
        compile,
        exec,
        size,
        first_stdout,
    ))
}

type CompileBuilder = fn(&Path, &Path, u8) -> Vec<String>;

fn bench_native(
    lang: Lang,
    spec: &BenchSpec<'_>,
    tmp: &Path,
    opt_level: u8,
) -> Result<LangReport, BenchError> {
    let (compiler, builder): (&str, CompileBuilder) = match lang {
        Lang::Cpp => (BIN_CLANG, build_cpp_command),
        Lang::Rust => (BIN_RUSTC, build_rust_command),
        // The Axle pipeline routes through `bench_axle`; reaching here is a
        // dispatch bug, surfaced as a typed error rather than a crash.
        Lang::Axle => return Err(BenchError::Internal(msg::native_received_axle())),
    };

    if probe_compiler(compiler).is_none() {
        return Err(BenchError::CompilerNotFound(compiler.to_string()));
    }

    let source = sibling_source(spec.input, lang.source_extension());
    if !source.exists() {
        return Err(BenchError::MissingComparisonSource {
            lang: lang.as_str().to_string(),
            path: source.display().to_string(),
        });
    }

    let bin_path = bin_path_for(tmp, &variant_stem(lang.as_str(), opt_level));
    let compile_cmd = builder(&source, &bin_path, opt_level);

    let compile = measure_compile(&compile_cmd, lang.as_str(), spec)?;
    let (exec, first_stdout) = measure_exec(&bin_path, lang.as_str(), spec)?;
    let size = fs::metadata(&bin_path).map(|m| m.len()).unwrap_or(0);

    Ok(make_lang_report(
        lang,
        opt_level,
        compile,
        exec,
        size,
        first_stdout,
    ))
}

fn measure_compile(cmd: &[String], lang: &str, spec: &BenchSpec<'_>) -> Result<Stats, BenchError> {
    // Run `--runs` measurements directly. The first run doubles as a
    // validation: a non-zero exit aborts before any further sampling.
    let mut wall_samples = Vec::with_capacity(spec.runs as usize);
    let mut user_samples: Vec<Option<f64>> = Vec::with_capacity(spec.runs as usize);
    let mut system_samples: Vec<Option<f64>> = Vec::with_capacity(spec.runs as usize);
    let mut rss_samples: Vec<Option<u64>> = Vec::with_capacity(spec.runs as usize);
    for _ in 0..spec.runs {
        let outcome = run_compile_once(cmd, lang)?;
        wall_samples.push(outcome.elapsed_ms);
        user_samples.push(outcome.user_ms);
        system_samples.push(outcome.system_ms);
        rss_samples.push(outcome.max_rss_kb);
    }
    Ok(Stats::from_samples(wall_samples)?
        .with_cpu_breakdown(&user_samples, &system_samples)
        .with_peak_rss(&rss_samples))
}

fn run_compile_once(cmd: &[String], lang: &str) -> Result<RunOutcome, BenchError> {
    let (head, tail) = cmd.split_first().ok_or_else(|| BenchError::CompileFailed {
        lang: lang.to_string(),
        code: -1,
        stderr: msg::empty_compile_command(),
    })?;
    let mut command = Command::new(head);
    command.args(tail);
    let outcome = time_command(&mut command)?;
    if !outcome.status.success() {
        return Err(BenchError::CompileFailed {
            lang: lang.to_string(),
            code: outcome.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&outcome.stderr).into_owned(),
        });
    }
    Ok(outcome)
}

fn measure_exec(
    bin_path: &Path,
    lang: &str,
    spec: &BenchSpec<'_>,
) -> Result<(Stats, String), BenchError> {
    // Warmup runs feed page caches and JIT-warm the linker loader.
    // Their timings are discarded from the final stats but used to
    // calibrate the run count when `--min-seconds` is set.
    let mut warmup_samples_ms = Vec::with_capacity(spec.warmup as usize);
    for _ in 0..spec.warmup {
        let outcome = run_exec_once(bin_path, lang)?;
        warmup_samples_ms.push(outcome.elapsed_ms);
    }

    let target_runs = derive_run_count(spec, &warmup_samples_ms);

    let mut wall_samples = Vec::with_capacity(target_runs as usize);
    let mut user_samples: Vec<Option<f64>> = Vec::with_capacity(target_runs as usize);
    let mut system_samples: Vec<Option<f64>> = Vec::with_capacity(target_runs as usize);
    let mut rss_samples: Vec<Option<u64>> = Vec::with_capacity(target_runs as usize);
    let mut first_stdout = String::new();
    for i in 0..target_runs {
        let outcome = run_exec_once(bin_path, lang)?;
        if i == 0 {
            first_stdout = String::from_utf8_lossy(&outcome.stdout).into_owned();
        }
        wall_samples.push(outcome.elapsed_ms);
        user_samples.push(outcome.user_ms);
        system_samples.push(outcome.system_ms);
        rss_samples.push(outcome.max_rss_kb);
    }
    let stats = Stats::from_samples(wall_samples)?
        .with_cpu_breakdown(&user_samples, &system_samples)
        .with_peak_rss(&rss_samples);
    Ok((stats, first_stdout))
}

/// Decide how many measured runs to perform. When `--min-seconds` is
/// unset, we honour `--runs` verbatim. When set, we estimate the
/// per-run cost from the **median** of the warmup samples (the cold
/// first run skews a plain average upward, leading to under-counting
/// of measured runs) and size the loop so the total wall-clock spent
/// measuring approximates the requested budget — clamped to
/// `[runs, MAX_AUTO_RUNS]`.
fn derive_run_count(spec: &BenchSpec<'_>, warmup_samples_ms: &[f64]) -> u32 {
    let Some(min_seconds) = spec.min_seconds else {
        return spec.runs;
    };
    if warmup_samples_ms.is_empty() {
        return spec.runs;
    }
    let mut sorted = warmup_samples_ms.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let n = sorted.len();
    let median_ms = if n.is_multiple_of(2) {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    } else {
        sorted[n / 2]
    };
    // Floor at 0.1 ms so a near-zero estimate doesn't blow the
    // computed run count past the cap before we even clamp it.
    let estimate_ms = median_ms.max(0.1);
    let target = (min_seconds * 1000.0 / estimate_ms).ceil() as u32;
    target.clamp(spec.runs, MAX_AUTO_RUNS)
}

fn run_exec_once(bin_path: &Path, lang: &str) -> Result<RunOutcome, BenchError> {
    let mut command = Command::new(bin_path);
    let outcome = time_command(&mut command)?;
    if !outcome.status.success() {
        return Err(BenchError::ExecFailed {
            lang: lang.to_string(),
            code: outcome.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&outcome.stderr).into_owned(),
        });
    }
    Ok(outcome)
}

/// Stem for the per-variant scratch binary: `<lang><sep><opt>`,
/// e.g. `axle_O3`. The separator lives in [`BENCH_BIN_OPT_SEP`] so
/// the layout is one-edit-only when it ever needs to change.
fn variant_stem(lang: &str, opt_level: u8) -> String {
    format!("{}{}{}", lang, BENCH_BIN_OPT_SEP, opt_level)
}

fn bin_path_for(tmp: &Path, name: &str) -> PathBuf {
    let mut p = tmp.to_path_buf();
    let suffix = if cfg!(windows) {
        BENCH_BIN_SUFFIX_WIN
    } else {
        BENCH_BIN_SUFFIX_UNIX
    };
    p.push(format!("{}{}", name, suffix));
    p
}

fn sibling_source(input: &Path, ext: &str) -> PathBuf {
    let mut p = input.to_path_buf();
    p.set_extension(ext);
    p
}

/// CRLF→LF + trailing-whitespace trim before comparing the first stdout
/// of every variant. Returns `true` when all variants agree (or there is
/// only one variant).
fn all_outputs_match(variants: &[LangReport]) -> bool {
    let mut iter = variants.iter();
    let first = match iter.next() {
        Some(v) => normalise(&v.first_stdout),
        None => return true,
    };
    for v in iter {
        if normalise(&v.first_stdout) != first {
            return false;
        }
    }
    true
}

fn normalise(s: &str) -> String {
    s.replace("\r\n", "\n").trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_strips_crlf_and_trailing() {
        assert_eq!(normalise("hello\r\n"), "hello");
        assert_eq!(normalise("a\nb\n  "), "a\nb");
    }

    #[test]
    fn sibling_source_swaps_extension() {
        let p = Path::new("/tmp/foo.axle");
        assert_eq!(sibling_source(p, "cpp"), PathBuf::from("/tmp/foo.cpp"));
    }

    fn spec_for(runs: u32, min_seconds: Option<f64>) -> BenchSpec<'static> {
        BenchSpec {
            input: Path::new("dummy.axle"),
            axle_bin: Path::new("axle"),
            opt_levels: vec![3],
            runs,
            warmup: 3,
            compare: Vec::new(),
            min_seconds,
        }
    }

    #[test]
    fn derive_run_count_honours_explicit_runs_when_no_budget() {
        let s = spec_for(10, None);
        assert_eq!(derive_run_count(&s, &[5.0, 5.0, 5.0]), 10);
    }

    #[test]
    fn derive_run_count_scales_short_programs_up() {
        // 1 ms avg, 30 s budget → 30_000 wanted, clamped to MAX_AUTO_RUNS.
        let s = spec_for(10, Some(30.0));
        assert_eq!(derive_run_count(&s, &[1.0, 1.0, 1.0]), MAX_AUTO_RUNS);
    }

    #[test]
    fn derive_run_count_scales_long_programs_down() {
        // 5000 ms avg, 30 s budget → 6 wanted, but floor is 10 (--runs).
        let s = spec_for(10, Some(30.0));
        assert_eq!(derive_run_count(&s, &[5000.0, 5000.0]), 10);
    }

    #[test]
    fn derive_run_count_uses_floor_on_empty_warmup() {
        let s = spec_for(7, Some(30.0));
        assert_eq!(derive_run_count(&s, &[]), 7);
    }

    #[test]
    fn derive_run_count_picks_reasonable_middle() {
        // 100 ms median, 30 s budget → 300 wanted, between floor and cap.
        let s = spec_for(10, Some(30.0));
        assert_eq!(derive_run_count(&s, &[100.0, 100.0, 100.0]), 300);
    }

    #[test]
    fn derive_run_count_uses_median_to_resist_cold_start() {
        // First warmup is cold (300 ms), steady-state is ~30 ms.
        // Median = 30 → 30s budget → 1000 runs (clamped under cap).
        let s = spec_for(10, Some(30.0));
        let count = derive_run_count(&s, &[300.0, 30.0, 30.0]);
        assert_eq!(count, 1000);
    }
}

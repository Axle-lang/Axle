//! Orchestration of `axle bench`: build every variant, then warm and measure
//! them all in interleaved rounds ([`crate::schedule`]).
//!
//! Three phases, each over every variant still standing:
//!
//! 1. **build** — `--runs` interleaved rounds of compiles by default, one with
//!    `--build-once` (and none timed with `--no-compile-timing`). A build is a
//!    measurement like a run: timing all of one variant's compiles before the
//!    next's would hand the drift to whichever came first;
//! 2. **warmup** — `--warmup` rounds, discarded, which also calibrate
//!    `--min-seconds`;
//! 3. **measure** — the measured rounds.
//!
//! `--pin` takes effect between the build and the warmup, so the measured runs
//! inherit it and the compiles never do ([`crate::pin`]).
//!
//! The runner invokes `axle build` (the binary that hosts this library) as a
//! subprocess instead of re-implementing the pipeline, so "compiling an Axle
//! file" means one thing, link line included.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use crate::consts::SCHEMA_VERSION;
use crate::error::{msg, BenchError};
use crate::lang::Lang;
use crate::meta::{probe_axle_version, Snapshot};
use crate::pin::pin_current_process;
use crate::process::{time_command, RunOutcome};
use crate::report::{compare_baseline, BenchReport, LangReport};
use crate::schedule::{rounds_for_budget, run_rounds, Standing};
use crate::stats::median;
use crate::stats::Stats;
use crate::variants::{plan, PlanInputs, Stake, Variant};

/// How the compiles are timed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompileTiming {
    /// `--runs` interleaved compiles per variant, reported like the runs.
    EveryRound,
    /// One compile per variant, reported as that single time.
    Once,
    /// One compile per variant, not reported.
    Untimed,
}

/// Whether the measured runs are pinned to one core at raised priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pinning {
    /// The runs go where the scheduler puts them.
    Off,
    /// `--pin`: one core, raised priority where the platform permits.
    On,
}

/// Inputs for [`run_benchmark`].
#[derive(Debug, Clone)]
pub struct BenchSpec<'a> {
    pub input: &'a Path,
    pub axle_bin: &'a Path,
    /// Opt levels to sweep, one variant per `(program, level)`. Out-of-range
    /// values are clamped to `3` by the per-language command builders.
    pub opt_levels: Vec<u8>,
    /// Measured rounds, or their floor under `min_seconds`.
    pub runs: u32,
    /// Discarded rounds before the measured ones.
    pub warmup: u32,
    /// Comparison languages, each with an explicit source or `None` for the
    /// sibling of `input`.
    pub compare: Vec<(Lang, Option<PathBuf>)>,
    /// A second compiler to build `input` with, measured beside the first.
    pub baseline: Option<&'a Path>,
    /// When `Some`, the measured round count is sized from the warmup so each
    /// variant is measured for about this many seconds; `runs` is the floor
    /// and [`MAX_AUTO_RUNS`] the ceiling.
    pub min_seconds: Option<f64>,
    pub compile_timing: CompileTiming,
    pub pinning: Pinning,
    /// The CPU every Axle build targets (`native` for the build machine), so the
    /// comparison languages, which always build for the host, are not given a
    /// wider instruction set than Axle. `None` keeps the compiler's baseline.
    pub target_cpu: Option<&'a str>,
}

/// Hard ceiling on auto-derived round counts. Even a 1 µs program would
/// otherwise demand 30 million rounds at `--min-seconds 30`.
pub const MAX_AUTO_RUNS: u32 = 5000;

/// A phase of the benchmark, for progress reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Every variant is compiled.
    Build,
    /// Unrecorded rounds that settle caches and clocks.
    Warmup,
    /// The recorded rounds.
    Measure,
}

/// Live progress signals. Rows are only final once every round is done, so
/// progress is reported per round and the rows arrive together at the end.
#[derive(Debug)]
pub enum BenchEvent<'a> {
    /// `round` of `rounds` of `phase` finished.
    Progress {
        phase: Phase,
        round: u32,
        rounds: u32,
    },
    /// A variant's final [`LangReport`].
    VariantFinished(&'a LangReport),
    /// A comparison variant was dropped; the benchmark continues.
    VariantSkipped { reason: String },
}

/// Runs the full benchmark. Buffered: [`run_benchmark_with_progress`] with a
/// no-op event sink.
pub fn run_benchmark(spec: BenchSpec<'_>) -> Result<BenchReport, BenchError> {
    run_benchmark_with_progress(spec, |_| {})
}

/// A variant with everything measured of it so far.
struct Measured {
    variant: Variant,
    compile: Vec<RunOutcome>,
    warmup_ms: Vec<f64>,
    exec: Vec<RunOutcome>,
}

/// Same as [`run_benchmark`], reporting progress through `on_event`.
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
    let (variants, mut warnings) = plan(&PlanInputs {
        input: spec.input,
        axle_bin: spec.axle_bin,
        baseline: spec.baseline,
        opt_levels: &spec.opt_levels,
        comparisons: &spec.compare,
        scratch: tmp.path(),
        target_cpu: spec.target_cpu,
    });
    for w in &warnings {
        on_event(BenchEvent::VariantSkipped { reason: w.clone() });
    }
    let mut measured: Vec<Measured> = variants
        .into_iter()
        .map(|variant| Measured {
            variant,
            compile: Vec::new(),
            warmup_ms: Vec::new(),
            exec: Vec::new(),
        })
        .collect();
    let mut standing = vec![Standing::Active; measured.len()];

    // 1. Build.
    let builds = match spec.compile_timing {
        CompileTiming::EveryRound => spec.runs,
        CompileTiming::Once | CompileTiming::Untimed => 1,
    };
    let mut dropped: Vec<(usize, BenchError)> = Vec::new();
    run_rounds(
        builds,
        &mut standing,
        |v, _| {
            let m = &mut measured[v];
            match run_once(&m.variant.compile_cmd, &m.variant.label, Failure::Compile) {
                Ok(o) => {
                    m.compile.push(o);
                    Ok(Standing::Active)
                }
                Err(e) => drop_or_fail(&m.variant, e, v, &mut dropped),
            }
        },
        |round| on_event(progress(Phase::Build, round, builds)),
    )?;

    // 2. Pin, so only the runs inherit it.
    if spec.pinning == Pinning::On {
        let pinned = pin_current_process();
        if !(pinned.affinity && pinned.priority) {
            warnings.push(msg::pin_partial(pinned));
        }
    }

    // 3. Warm up, then 4. measure.
    let run = |m: &Measured| {
        let argv = [m.variant.bin.display().to_string()];
        run_once(&argv, &m.variant.label, Failure::Exec)
    };
    run_rounds(
        spec.warmup,
        &mut standing,
        |v, _| match run(&measured[v]) {
            Ok(o) => {
                measured[v].warmup_ms.push(o.elapsed_ms);
                Ok(Standing::Active)
            }
            Err(e) => drop_or_fail(&measured[v].variant, e, v, &mut dropped),
        },
        |round| on_event(progress(Phase::Warmup, round, spec.warmup)),
    )?;
    let rounds = match spec.min_seconds {
        Some(budget) => {
            let medians: Vec<f64> = measured
                .iter()
                .zip(&standing)
                .filter(|(_, s)| **s == Standing::Active)
                .filter_map(|(m, _)| median(&m.warmup_ms))
                .collect();
            rounds_for_budget(budget, &medians, spec.runs, MAX_AUTO_RUNS)
        }
        None => spec.runs,
    };
    run_rounds(
        rounds,
        &mut standing,
        |v, _| match run(&measured[v]) {
            Ok(o) => {
                measured[v].exec.push(o);
                Ok(Standing::Active)
            }
            Err(e) => drop_or_fail(&measured[v].variant, e, v, &mut dropped),
        },
        |round| on_event(progress(Phase::Measure, round, rounds)),
    )?;

    for (v, e) in &dropped {
        let variant = &measured[*v].variant;
        let reason = msg::variant_skipped(&variant.label, variant.opt_level, e);
        on_event(BenchEvent::VariantSkipped {
            reason: reason.clone(),
        });
        warnings.push(reason);
    }

    let mut reports = Vec::new();
    for (m, s) in measured.into_iter().zip(standing) {
        if s == Standing::Dropped {
            continue;
        }
        let report = report_of(m, spec.compile_timing)?;
        on_event(BenchEvent::VariantFinished(&report));
        reports.push(report);
    }
    let comparisons = compare_baseline(&reports);
    Ok(BenchReport {
        schema_version: SCHEMA_VERSION,
        input: spec.input.display().to_string(),
        outputs_match: all_outputs_match(&reports),
        variants: reports,
        comparisons,
        warnings,
        meta: Snapshot::capture(&probe_axle_version(spec.axle_bin)),
    })
}

fn progress(phase: Phase, round: u32, rounds: u32) -> BenchEvent<'static> {
    BenchEvent::Progress {
        phase,
        round,
        rounds,
    }
}

/// A best-effort variant's failure drops it (recorded in `dropped`); a
/// required one's fails the benchmark.
fn drop_or_fail(
    variant: &Variant,
    e: BenchError,
    index: usize,
    dropped: &mut Vec<(usize, BenchError)>,
) -> Result<Standing, BenchError> {
    match variant.stake {
        Stake::Required => Err(e),
        Stake::BestEffort => {
            dropped.push((index, e));
            Ok(Standing::Dropped)
        }
    }
}

fn report_of(m: Measured, timing: CompileTiming) -> Result<LangReport, BenchError> {
    let compile = match timing {
        CompileTiming::Untimed => None,
        CompileTiming::EveryRound | CompileTiming::Once => Some(Stats::from_runs(&m.compile)?),
    };
    let first_stdout = m
        .exec
        .first()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let exec = Stats::from_runs(&m.exec)?;
    Ok(LangReport {
        language: m.variant.label,
        opt_level: m.variant.opt_level,
        compile,
        exec,
        binary_size_bytes: fs::metadata(&m.variant.bin).map_or(0, |md| md.len()),
        first_stdout,
    })
}

/// Which step a non-zero exit failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    Compile,
    Exec,
}

/// Run `argv` once, timed; a non-zero exit is an error of `failure`'s kind.
fn run_once(argv: &[String], label: &str, failure: Failure) -> Result<RunOutcome, BenchError> {
    let (head, tail) = argv
        .split_first()
        .ok_or_else(|| BenchError::CompileFailed {
            lang: label.to_string(),
            code: -1,
            stderr: msg::empty_compile_command(),
        })?;
    let mut command = Command::new(head);
    command.args(tail);
    let outcome = time_command(&mut command)?;
    if outcome.status.success() {
        return Ok(outcome);
    }
    let (lang, code) = (label.to_string(), outcome.status.code().unwrap_or(-1));
    let stderr = String::from_utf8_lossy(&outcome.stderr).into_owned();
    Err(match failure {
        Failure::Compile => BenchError::CompileFailed { lang, code, stderr },
        Failure::Exec => BenchError::ExecFailed { lang, code, stderr },
    })
}

/// CRLF→LF + trailing-whitespace trim before comparing the first stdout of
/// every variant. `true` when all variants agree (or there is only one).
fn all_outputs_match(variants: &[LangReport]) -> bool {
    let mut iter = variants.iter();
    let Some(first) = iter.next().map(|v| normalise(&v.first_stdout)) else {
        return true;
    };
    iter.all(|v| normalise(&v.first_stdout) == first)
}

fn normalise(s: &str) -> String {
    s.replace("\r\n", "\n").trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use std::process::ExitStatus;

    use super::*;

    /// A run that reported no CPU or peak RSS would be indistinguishable from
    /// one that used none, so both series must carry what the host measured.
    #[test]
    fn test_report_of_carries_the_cpu_and_peak_rss_of_both_series() {
        let run = |elapsed_ms: f64, rss_kb: u64| RunOutcome {
            elapsed_ms,
            user_ms: Some(elapsed_ms / 2.0),
            system_ms: Some(elapsed_ms / 4.0),
            max_rss_kb: Some(rss_kb),
            status: ExitStatus::default(),
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        let m = Measured {
            variant: Variant {
                label: "axle".into(),
                opt_level: 3,
                stake: Stake::Required,
                compile_cmd: Vec::new(),
                bin: PathBuf::new(),
            },
            compile: vec![run(20.0, 512)],
            warmup_ms: Vec::new(),
            exec: vec![run(5.0, 128)],
        };
        let report = report_of(m, CompileTiming::EveryRound).expect("a report");
        let compile = report.compile.expect("a timed compile");
        assert_eq!(compile.peak_max_rss_kb, Some(512));
        assert_eq!(compile.mean_user_ms, Some(10.0));
        assert_eq!(report.exec.peak_max_rss_kb, Some(128));
    }

    #[test]
    fn test_normalise_strips_crlf_and_trailing() {
        assert_eq!(normalise("hello\r\n"), "hello");
        assert_eq!(normalise("a\nb\n  "), "a\nb");
    }

    #[test]
    fn test_drop_or_fail_drops_a_comparison_and_fails_on_the_input() {
        let variant = |stake| Variant {
            label: "cpp".into(),
            opt_level: 3,
            stake,
            compile_cmd: Vec::new(),
            bin: PathBuf::new(),
        };
        let mut dropped = Vec::new();
        let err = || BenchError::Internal("x".into());
        assert_eq!(
            drop_or_fail(&variant(Stake::BestEffort), err(), 4, &mut dropped).unwrap(),
            Standing::Dropped
        );
        assert_eq!(dropped.len(), 1);
        assert!(drop_or_fail(&variant(Stake::Required), err(), 0, &mut dropped).is_err());
    }

    #[test]
    fn test_run_once_reports_an_empty_command_as_a_compile_failure() {
        assert!(matches!(
            run_once(&[], "axle", Failure::Compile),
            Err(BenchError::CompileFailed { .. })
        ));
    }
}

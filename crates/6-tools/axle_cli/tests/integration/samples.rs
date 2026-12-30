//! The dynamic sample harnesses — the executable language contract.
//!
//! Scans `tests/samples/{compile_pass,compile_fail}` and, for each
//! `.axle`, runs the full analysis pipeline. Samples carrying a
//! `// EXPECTED_EXIT: N` header additionally compile + execute the
//! binary and assert the exit code. All three passes fan out across the
//! bounded [`crate::parallel`] pool so the suite scales with the host's
//! cores. Keeping coverage test-file-driven means new runtime features
//! ship as `.axle` samples rather than extra Rust tests.
//!
//! A sample that misses its exit code is re-run ([`REPEATS_ON_FAILURE`])
//! before the miss is believed: one run cannot tell a wrong program from one
//! racing on shared state. The repeats compare exit code and output together:
//! a program wrong the same way every time is charged to the compiler, and one
//! that disagrees with itself is reported as unstable — a race in the sample or
//! in the compiled code, which the harness cannot tell apart.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use axle_cli::pipeline::{analyze_capturing, run_check_pipeline, AnalysisOutcome};

use crate::parallel::{parallel_map, parallel_map_self_bounded, worker_count};
use crate::run::{run_under_watchdog, RunOutcome, RUN_TIMEOUT};
use crate::support::{
    collect_axle_files, compile_sample_to_exe, expected_error_code, expected_exit_code,
    expected_stderr, expected_stdout, live_log, normalize_exit_code, outcome_matches_expected,
    outcome_summary, workspace_root,
};

/// A single `// EXPECTED_EXIT: N` sample, materialised once so workers
/// can compile + run it without re-reading the file.
struct ExitTarget {
    name: String,
    source: String,
    source_path: String,
    expected: i32,
    /// Substring stderr must carry, when the sample names one.
    expected_stderr: Option<String>,
    /// The lines stdout must be, when the sample declares any.
    expected_stdout: Vec<String>,
}

/// How many further times a sample that missed its expectation is run before
/// the miss is believed. Only the failing path repeats, so a passing corpus
/// pays one execution per sample.
const REPEATS_ON_FAILURE: usize = 4;

/// What one execution of a sample answered.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Observed {
    exit: Option<i32>,
    stdout: Vec<u8>,
}

/// What the repeats decided about a first run that missed its expectation.
enum RepeatVerdict {
    /// Every repeat answered what the first run did: the compiler's to answer.
    ConsistentlyWrong,
    /// A repeat answered something else: the program has no stable answer,
    /// whether the sample or the compiled code is what races.
    Unstable { repeat: Option<Observed> },
}

/// Compile + run outcome for one [`ExitTarget`], carrying the timings
/// and (on mismatch) the captured output for the failure report.
enum ExitOutcome {
    Pass {
        compile_ms: u128,
        run_ms: u128,
    },
    Timeout {
        compile_ms: u128,
        run_ms: u128,
    },
    WrongExit {
        compile_ms: u128,
        run_ms: u128,
        actual: Option<i32>,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
    /// The sample answered differently from one run to the next — a race in
    /// the sample, or one in the compiler or runtime (a double free and a
    /// scheduler race answer nondeterministically too).
    Unstable {
        compile_ms: u128,
        run_ms: u128,
        first: String,
        repeat: String,
    },
}

/// What a run answered, or `None` for one that did not answer at all.
///
/// A timeout is not an exit code: a hang is reported on its own before the
/// repeats are reached.
fn answer_of(outcome: &RunOutcome) -> Option<Observed> {
    match outcome {
        RunOutcome::TimedOut => None,
        RunOutcome::Exited { code, stdout, .. } => Some(Observed {
            exit: normalize_exit_code(*code),
            stdout: stdout.clone(),
        }),
    }
}

/// Render one answer for a failure report: the exit code, then whatever the
/// sample printed — lossy and truncated, so a chatty program cannot bury the
/// line that differs.
fn render_answer(answer: Option<&Observed>) -> String {
    const LIMIT: usize = 200;
    let Some(observed) = answer else {
        return "no answer (timed out)".to_string();
    };
    let text = String::from_utf8_lossy(&observed.stdout);
    let text = text.trim_end();
    if text.is_empty() {
        format!("exit {:?}", observed.exit)
    } else if text.chars().count() <= LIMIT {
        format!("exit {:?}, stdout {}", observed.exit, text)
    } else {
        let head: String = text.chars().take(LIMIT).collect();
        format!("exit {:?}, stdout {}…", observed.exit, head)
    }
}

/// The whole rule of [`REPEATS_ON_FAILURE`], over answers already taken.
///
/// Separate from the running so the rule can be tested on answers no sample
/// exhibits on demand, such as a program disagreeing with itself.
fn judge_repeats(first: &Option<Observed>, repeats: &[Option<Observed>]) -> RepeatVerdict {
    match repeats.iter().find(|repeat| *repeat != first) {
        Some(repeat) => RepeatVerdict::Unstable {
            repeat: repeat.clone(),
        },
        None => RepeatVerdict::ConsistentlyWrong,
    }
}

/// Does stderr carry what the sample said it would?
///
/// A sample that names no text asserts nothing here — most do not need to.
/// The ones that do are those whose exit code is shared with another guard.
fn stderr_matches(t: &ExitTarget, stderr: &[u8]) -> bool {
    match &t.expected_stderr {
        None => true,
        Some(want) => String::from_utf8_lossy(stderr).contains(want.as_str()),
    }
}

/// Did the program print the lines the sample declares, those and no others?
///
/// A sample that declares none asserts nothing here.
fn stdout_matches(expected: &[String], stdout: &[u8]) -> bool {
    let printed = String::from_utf8_lossy(stdout);
    expected.is_empty() || printed.lines().map(str::trim).eq(expected)
}

/// Compile a sample to a fresh exe, run it under the [`RUN_TIMEOUT`]
/// watchdog, and classify the result. Pure per-sample work — safe to
/// call from any worker thread.
///
/// A miss is re-run [`REPEATS_ON_FAILURE`] times; only a first answer the
/// repeats agree with reaches `WrongExit`.
fn run_exit_sample(t: &ExitTarget) -> ExitOutcome {
    let started = Instant::now();
    let exe = compile_sample_to_exe(&t.name, &t.source, &t.source_path);
    let compile_ms = started.elapsed().as_millis();

    let run_started = Instant::now();
    let first = run_under_watchdog(exe.path(), RUN_TIMEOUT);

    if let RunOutcome::Exited {
        code,
        stdout,
        stderr,
    } = &first
    {
        if normalize_exit_code(*code) == Some(t.expected)
            && stderr_matches(t, stderr)
            && stdout_matches(&t.expected_stdout, stdout)
        {
            return ExitOutcome::Pass {
                compile_ms,
                run_ms: run_started.elapsed().as_millis(),
            };
        }
    }
    // A hang costs the whole watchdog, so it is reported here rather than paid
    // for once per repeat.
    if matches!(first, RunOutcome::TimedOut) {
        return ExitOutcome::Timeout {
            compile_ms,
            run_ms: run_started.elapsed().as_millis(),
        };
    }

    let first_answer = answer_of(&first);
    let repeats: Vec<Option<Observed>> = (0..REPEATS_ON_FAILURE)
        .map(|_| answer_of(&run_under_watchdog(exe.path(), RUN_TIMEOUT)))
        .collect();
    if let RepeatVerdict::Unstable { repeat } = judge_repeats(&first_answer, &repeats) {
        return ExitOutcome::Unstable {
            compile_ms,
            run_ms: run_started.elapsed().as_millis(),
            first: render_answer(first_answer.as_ref()),
            repeat: render_answer(repeat.as_ref()),
        };
    }

    let run_ms = run_started.elapsed().as_millis();
    match first {
        // Unreachable: a timeout returned above. Named rather than wildcarded
        // so a new `RunOutcome` variant stops this compiling.
        RunOutcome::TimedOut => ExitOutcome::Timeout { compile_ms, run_ms },
        RunOutcome::Exited {
            code,
            stdout,
            stderr,
        } => ExitOutcome::WrongExit {
            compile_ms,
            run_ms,
            actual: normalize_exit_code(code),
            stdout,
            stderr,
        },
    }
}

/// Env var naming the substring a corpus run is narrowed to.
const SAMPLE_FILTER_VAR: &str = "AXLE_SAMPLE_FILTER";

/// `AXLE_SAMPLE_FILTER=<substring>` narrows a corpus run to the samples whose
/// path carries the substring, so one sample re-runs through the whole
/// harness. A name matching nothing anywhere is a typo, and fails the run
/// rather than passing three empty suites green.
fn narrowed(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let Some(filter) = env::var_os(SAMPLE_FILTER_VAR) else {
        return files;
    };
    let filter = filter.to_string_lossy();
    let kept: Vec<PathBuf> = files
        .into_iter()
        .filter(|path| path.to_string_lossy().contains(&*filter))
        .collect();
    assert!(
        !kept.is_empty() || corpus_names_sample(&filter),
        "{SAMPLE_FILTER_VAR}={filter:?} matches no sample under tests/samples"
    );
    kept
}

/// Does the filter name a sample anywhere in the corpus? The three tests share
/// one knob, so a name living in `compile_fail` legitimately leaves the
/// `compile_pass` suites with nothing to run — the filter is written against
/// the sample a developer is chasing, not against the category it lives in.
fn corpus_names_sample(filter: &str) -> bool {
    ["compile_pass", "compile_fail", "pending_features"]
        .iter()
        .map(|category| workspace_root().join("tests/samples").join(category))
        .filter(|dir| dir.exists())
        .any(|dir| {
            collect_axle_files(&dir)
                .iter()
                .any(|path| path.to_string_lossy().contains(filter))
        })
}

/// Scan `tests/samples/compile_pass/` for samples declaring
/// `// EXPECTED_EXIT: N`. For each, compile + execute + assert the
/// exit code. The compile + run of each sample fans out across
/// [`worker_count`] threads.
#[test]
fn compile_pass_samples_with_expected_exit_run_correctly() {
    let samples_dir = workspace_root().join("tests/samples/compile_pass");
    let all_files = narrowed(collect_axle_files(&samples_dir));
    let mut targets = Vec::new();
    for path in all_files {
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("IO error reading {:?}: {}", path, e));
        if let Some(expected) = expected_exit_code(&source) {
            let relative = path.strip_prefix(&samples_dir).unwrap();
            targets.push(ExitTarget {
                name: relative.to_string_lossy().to_string(),
                source_path: path.to_string_lossy().to_string(),
                expected_stderr: expected_stderr(&source),
                expected_stdout: expected_stdout(&source),
                source,
                expected,
            });
        }
    }

    // A harness that found nothing passes everything. An empty filter selects
    // everything, so it gets the full-corpus question too.
    if env::var_os(SAMPLE_FILTER_VAR).is_none_or(|filter| filter.is_empty()) {
        assert!(
            !targets.is_empty(),
            "no sample under tests/samples/compile_pass declares EXPECTED_EXIT"
        );
    }

    let total_start = Instant::now();
    live_log(&format!(
        "[expected_exit] {} sample(s) (compile + run, {} workers)",
        targets.len(),
        worker_count()
    ));

    // Each item compiles and runs, so it takes its own permits where those
    // start — see [`crate::parallel`].
    let outcomes = parallel_map_self_bounded(&targets, run_exit_sample);

    let mut checked = 0;
    let mut failures: Vec<String> = Vec::new();
    for (t, outcome) in targets.iter().zip(outcomes) {
        match outcome {
            ExitOutcome::Pass { compile_ms, run_ms } => {
                checked += 1;
                live_log(&format!(
                    "  ok build {:>5} ms | run {:>4} ms | {} (exit {})",
                    compile_ms, run_ms, t.name, t.expected
                ));
            }
            ExitOutcome::Timeout { compile_ms, run_ms } => {
                live_log(&format!(
                    "  FAIL build {:>5} ms | run {:>4} ms | {} (TIMEOUT after {}s)",
                    compile_ms,
                    run_ms,
                    t.name,
                    RUN_TIMEOUT.as_secs(),
                ));
                failures.push(format!(
                    "{}: run timeout (>{}s)",
                    t.name,
                    RUN_TIMEOUT.as_secs()
                ));
            }
            ExitOutcome::WrongExit {
                compile_ms,
                run_ms,
                actual,
                stdout,
                stderr,
            } => {
                live_log(&format!(
                    "  FAIL build {:>5} ms | run {:>4} ms | {} (expected {}, got {:?})",
                    compile_ms, run_ms, t.name, t.expected, actual
                ));
                // Surface the captured output on failure so the user can
                // tell *why* the exit code was wrong without re-running.
                if !stdout.is_empty() {
                    live_log(&format!(
                        "      stdout: {}",
                        String::from_utf8_lossy(&stdout).trim_end(),
                    ));
                }
                if !stderr.is_empty() {
                    live_log(&format!(
                        "      stderr: {}",
                        String::from_utf8_lossy(&stderr).trim_end(),
                    ));
                }
                failures.push(format!(
                    "{}: expected exit {}, got {:?}{}",
                    t.name,
                    t.expected,
                    actual,
                    match stdout_matches(&t.expected_stdout, &stdout) {
                        true => "",
                        false => ", and stdout is not the lines the sample declares",
                    }
                ));
            }
            ExitOutcome::Unstable {
                compile_ms,
                run_ms,
                first,
                repeat,
            } => {
                live_log(&format!(
                    "  FAIL build {:>5} ms | run {:>4} ms | {} (NOT DETERMINISTIC)",
                    compile_ms, run_ms, t.name
                ));
                live_log(&format!("      first run: {first}"));
                live_log(&format!("      a rerun:   {repeat}"));
                failures.push(format!(
                    "{}: no stable answer — one run answered {first} and a rerun \
                     answered {repeat}, so the declared exit {} describes what this \
                     program does only sometimes. Either the sample races on a \
                     schedule it does not control, or the compiler or runtime does: \
                     a double free, a use after free or a scheduler race shows the \
                     same way. Rule out the second before rewriting the sample",
                    t.name, t.expected
                ));
            }
        }
    }

    live_log(&format!(
        "[expected_exit] {} passed in {} ms",
        checked,
        total_start.elapsed().as_millis()
    ));
    if !failures.is_empty() {
        live_log(&format!("[expected_exit] failed: {:#?}", failures));
    }
    assert!(
        failures.is_empty(),
        "{} sample(s) with EXPECTED_EXIT failed: {:#?}",
        failures.len(),
        failures
    );
}

#[test]
fn compile_pass_samples_pass_full_pipeline() {
    let samples_dir = workspace_root().join("tests/samples/compile_pass");

    if !samples_dir.exists() {
        panic!("compile_pass directory not found at: {:?}", samples_dir);
    }

    let files = narrowed(collect_axle_files(&samples_dir));
    // The non-vacuity question the executable corpus asks.
    if env::var_os(SAMPLE_FILTER_VAR).is_none_or(|filter| filter.is_empty()) {
        assert!(
            !files.is_empty(),
            "no sample under tests/samples/compile_pass — this suite would pass \
             vacuously"
        );
    }
    let total_start = Instant::now();
    live_log(&format!(
        "[compile_pass] {} sample(s) ({} workers)",
        files.len(),
        worker_count()
    ));

    // `run_check_pipeline` is a pure analysis (lex → parse → sema), so
    // each sample is independent — fan out and collect `(name, ok, ms)`
    // in input order.
    let results = parallel_map(&files, |path| {
        let relative = path.strip_prefix(&samples_dir).unwrap();
        let name = relative.to_string_lossy().to_string();
        let source =
            fs::read_to_string(path).unwrap_or_else(|e| panic!("IO error reading {}: {}", name, e));
        let started = Instant::now();
        let ok = run_check_pipeline(&source, &name).is_ok();
        (name, ok, started.elapsed().as_millis())
    });

    let mut failures = vec![];
    let mut success_count = 0;
    for (name, ok, elapsed_ms) in &results {
        if *ok {
            success_count += 1;
            live_log(&format!("  ok {:>5} ms  {}", elapsed_ms, name));
        } else {
            failures.push(name.clone());
            live_log(&format!("  FAIL {:>5} ms  {}", elapsed_ms, name));
        }
    }

    live_log(&format!(
        "[compile_pass] {} passed in {} ms",
        success_count,
        total_start.elapsed().as_millis()
    ));
    if !failures.is_empty() {
        live_log(&format!("[compile_pass] failed: {:?}", failures));
    }

    assert!(
        failures.is_empty(),
        "Pipeline failed for {} compile_pass samples: {:?}",
        failures.len(),
        failures
    );
}

#[test]
fn compile_fail_samples_fail_as_expected() {
    let samples_dir = workspace_root().join("tests/samples/compile_fail");

    if !samples_dir.exists() {
        panic!("compile_fail directory not found at: {:?}", samples_dir);
    }

    let files = narrowed(collect_axle_files(&samples_dir));
    // The non-vacuity question the two compile_pass suites ask.
    if env::var_os(SAMPLE_FILTER_VAR).is_none_or(|filter| filter.is_empty()) {
        assert!(
            !files.is_empty(),
            "no sample under tests/samples/compile_fail — this suite would pass \
             vacuously"
        );
    }
    let total_start = Instant::now();
    live_log(&format!(
        "[compile_fail] {} sample(s) ({} workers)",
        files.len(),
        worker_count()
    ));

    // Each sample is analysed independently; the worker returns
    // `(name, passed_check, label, elapsed_ms)` where `label` is the
    // pass annotation or the mismatch detail, ready for logging.
    let results = parallel_map(&files, |path| {
        let relative = path.strip_prefix(&samples_dir).unwrap();
        let name = relative.to_string_lossy().to_string();
        let source =
            fs::read_to_string(path).unwrap_or_else(|e| panic!("IO error reading {}: {}", name, e));

        let started = Instant::now();
        let outcome = analyze_capturing(&source, &name);
        let elapsed_ms = started.elapsed().as_millis();

        // Two-tier check:
        //  1. A `compile_fail` sample MUST fail somewhere in lex / parse /
        //     sema — otherwise it demonstrates nothing.
        //  2. If it carries a `// EXPECT_ERROR: <code>` header, the failure
        //     MUST match that code; without the header any error is accepted.
        let expected = expected_error_code(&source);
        let passed_check = match (&outcome, &expected) {
            (AnalysisOutcome::Passed, _) => false,
            (_, Some(code)) => outcome_matches_expected(&outcome, code),
            (_, None) => true,
        };
        let label = if passed_check {
            match expected.as_deref() {
                Some(code) => format!("expected {}", code),
                None => "any error (no EXPECT_ERROR header)".into(),
            }
        } else {
            match expected.as_deref() {
                Some(code) => format!("expected {}, got {}", code, outcome_summary(&outcome)),
                None => "should have failed but passed".into(),
            }
        };
        (name, passed_check, label, elapsed_ms)
    });

    let mut failures = vec![];
    let mut success_count = 0;
    for (name, passed_check, label, elapsed_ms) in &results {
        if *passed_check {
            success_count += 1;
            live_log(&format!("  ok {:>5} ms  {} ({})", elapsed_ms, name, label));
        } else {
            failures.push(format!("{}: {}", name, label));
            live_log(&format!(
                "  FAIL {:>5} ms  {} ({})",
                elapsed_ms, name, label
            ));
        }
    }

    live_log(&format!(
        "[compile_fail] {} correctly failed in {} ms",
        success_count,
        total_start.elapsed().as_millis()
    ));
    if !failures.is_empty() {
        live_log(&format!("[compile_fail] failures: {:#?}", failures));
    }

    assert!(
        failures.is_empty(),
        "compile_fail samples failed expectations: {:#?}",
        failures
    );
}

#[cfg(test)]
mod tests {
    use super::{expected_stdout, judge_repeats, stdout_matches, Observed, RepeatVerdict};

    /// The declared lines are the whole output, in order; no declaration asks
    /// nothing, and a header below the first line of code is not one.
    #[test]
    fn test_stdout_matches_the_declared_lines_and_no_others() {
        let declared = expected_stdout(
            "// EXPECTED_EXIT: 0\n// EXPECTED_STDOUT: 7\n// EXPECTED_STDOUT: a b\n\
             fn main() : i32 { return 0; }\n// EXPECTED_STDOUT: late\n",
        );
        assert_eq!(declared, ["7", "a b"]);
        assert!(stdout_matches(&declared, b"7\r\na b\r\n"));
        for printed in ["7\n", "a b\n7\n", "7\na b\nmore\n", "{n}\na b\n", ""] {
            assert!(
                !stdout_matches(&declared, printed.as_bytes()),
                "{printed:?}"
            );
        }
        assert!(stdout_matches(&[], b"anything\n"));
    }

    /// A run that exited with `exit` and printed nothing.
    fn answered(exit: i32) -> Option<Observed> {
        Some(Observed {
            exit: Some(exit),
            stdout: Vec::new(),
        })
    }

    /// A run that never answered: `answer_of` maps a hang to `None`.
    fn hung() -> Option<Observed> {
        None
    }

    /// A program wrong the same way every time is charged to the compiler.
    #[test]
    fn test_judge_repeats_a_stable_wrong_answer_charges_the_compiler() {
        let first = answered(3);
        let repeats = [answered(3), answered(3), answered(3)];
        assert!(matches!(
            judge_repeats(&first, &repeats),
            RepeatVerdict::ConsistentlyWrong
        ));
    }

    /// A sample answering two ways is reported unstable, not as a stable miss.
    #[test]
    fn test_judge_repeats_a_different_answer_is_unstable() {
        let first = answered(3);
        let repeats = [answered(3), answered(0), answered(3)];
        match judge_repeats(&first, &repeats) {
            RepeatVerdict::Unstable { repeat } => {
                assert_eq!(repeat, answered(0), "the verdict carries what differed");
            }
            RepeatVerdict::ConsistentlyWrong => {
                panic!("a sample that answered two ways was reported as a stable miss")
            }
        }
    }

    /// A hang is not an exit code: a first run that exited and a repeat that
    /// hung disagree.
    #[test]
    fn test_judge_repeats_a_repeat_that_hung_is_a_disagreement() {
        let first = answered(3);
        let repeats = [answered(3), hung(), answered(3)];
        assert!(
            matches!(
                judge_repeats(&first, &repeats),
                RepeatVerdict::Unstable { .. }
            ),
            "a repeat that hung agreed with a run that exited"
        );
    }

    /// With no repeat to contradict it, the one run stands and charges the
    /// compiler.
    #[test]
    fn test_judge_repeats_no_repeats_charges_the_compiler() {
        assert!(matches!(
            judge_repeats(&answered(3), &[]),
            RepeatVerdict::ConsistentlyWrong
        ));
    }
}

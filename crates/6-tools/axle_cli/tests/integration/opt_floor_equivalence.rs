//! One property: **every optimisation level produces programs that behave the
//! same.**
//!
//! # Why this is the expensive guard and worth its cost
//!
//! `-O0` runs none of the optional HIR transforms; `-O1` runs all of them. If a
//! program's observable behaviour differs between the two, one of two things is
//! true, and both are serious: either a transform is a miscompile, or a pass
//! classified as optional is load-bearing and the floor is not a valid
//! configuration to ship.
//!
//! `-O2` adds LLVM's own pipeline behind those transforms, and it is compared
//! against the same floor for a reason the first pair cannot cover: the levels
//! that run LLVM are a different failure surface, and nothing else in the tree
//! looks at them. Every other run guard compiles at the default. A miscompile
//! that only appears once the optimiser has folded, hoisted or eliminated —
//! including a trap path whose diagnostic is right and whose exit code is not —
//! is invisible until someone builds a release, and by then the level is the
//! only thing that changed.
//!
//! Neither is visible to any other guard in the tree. The run-only corpus
//! (`samples::compile_pass_samples_with_expected_exit_run_correctly`) compiles at
//! one level, so a transform that fixes up what an earlier one broke passes it;
//! the IR-text guards read a single level's module. This is the pair, and it is
//! the anti-double-free tripwire doubled: a leak, a double free or a
//! use-after-free introduced at one level and not the other shows up here as a
//! differing exit code, which is exactly how the corpus catches those.
//!
//! # A level is measured before it is compared
//!
//! Each level's binary is run `RUNS_PER_LEVEL` times and must first agree with
//! itself: a sample racing on shared state answers differently run to run, and
//! one run per level would charge that to the compiler. A level that disagrees
//! with itself is reported as a non-deterministic sample; only stable levels
//! are held against one another, and a miscompile, being stable, still fails.
//!
//! # What is compared, and what is not
//!
//! Exit code and stdout, byte for byte. Stderr is excluded: the runtime writes
//! diagnostics there (`--alloc-stats` tallies, allocator warnings) that can carry
//! run-dependent detail, and a guard that reddens on noise gets disabled.
//!
//! The two builds are compared to **each other**, not to the sample's declared
//! `// EXPECTED_EXIT`. That header is already asserted at the default level by
//! the run-only corpus; asserting it again here would duplicate that guard while
//! missing the case both levels get identically wrong — which the differential
//! is not the right instrument for anyway.

use std::fs;

use axle_codegen::OptLevel;

use crate::parallel::{parallel_map_self_bounded, worker_count};
use crate::run::{run_under_watchdog, RunOutcome, RUN_TIMEOUT};
use crate::support::{
    collect_axle_files, compile_sample_to_exe_at, expected_exit_code, live_log,
    normalize_exit_code, workspace_root,
};

/// The levels held against the floor. `-O1` is the default and covers the HIR
/// transforms; `-O2` is the first level that runs LLVM's own pipeline, and
/// carries `-O3` with it — the two differ in how hard LLVM tries, not in which
/// guarantees it may break, so paying for a third build buys a smaller
/// increment than the first two and the same failure class.
const AGAINST_THE_FLOOR: [OptLevel; 2] = [OptLevel::O1, OptLevel::O2];

/// How many times one level's binary is run before its behaviour counts as a
/// fact about that level. One run cannot tell a stable program from a coin
/// flip, and the build, done once per level, dominates the cost.
const RUNS_PER_LEVEL: usize = 3;

/// One sample to build at each level, materialised once so a worker never
/// re-reads the file.
struct Target {
    name: String,
    source: String,
    source_path: String,
}

/// What one run of one sample did.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Observed {
    exit: Option<i32>,
    stdout: Vec<u8>,
}

/// What one sample contributed to the guard's verdict.
#[derive(Debug)]
enum Verdict {
    Agrees,
    /// No comparison is meaningful: the sample answers differently run to run.
    NonDeterministic(String),
    /// The levels disagree, on a sample each level answered consistently.
    Diverges(String),
}

/// Compile `t` at `opt` once, then run that binary `RUNS_PER_LEVEL` times.
///
/// A timeout reports `exit: None`, which differs from every real exit code — so
/// a transform that turns a terminating program into a hanging one (or the
/// reverse) is a difference rather than a hung suite.
fn observe(t: &Target, opt: OptLevel) -> Vec<Observed> {
    let exe = compile_sample_to_exe_at(&t.name, &t.source, &t.source_path, opt);
    (0..RUNS_PER_LEVEL)
        .map(|_| match run_under_watchdog(exe.path(), RUN_TIMEOUT) {
            RunOutcome::TimedOut => Observed {
                exit: None,
                stdout: Vec::new(),
            },
            RunOutcome::Exited { code, stdout, .. } => Observed {
                exit: normalize_exit_code(code),
                stdout,
            },
        })
        .collect()
}

/// The distinct answers in `runs`, in the order they were first seen.
///
/// One entry means every run agreed; more than one is a sample disagreeing with
/// itself.
fn distinct(runs: &[Observed]) -> Vec<&Observed> {
    let mut seen: Vec<&Observed> = Vec::new();
    for run in runs {
        if !seen.contains(&run) {
            seen.push(run);
        }
    }
    seen
}

/// Render a run-set for a failure report: a stable level renders one answer, an
/// unstable one renders each, so the report names what actually varied.
fn render_runs(runs: &[Observed]) -> String {
    distinct(runs)
        .iter()
        .map(|observed| {
            format!(
                "exit {:?} stdout {}",
                observed.exit,
                render(&observed.stdout)
            )
        })
        .collect::<Vec<String>>()
        .join(" | ")
}

/// The verdict for one sample: measure each level, then classify what was seen.
fn verdict_for(t: &Target) -> Verdict {
    let floor = observe(t, OptLevel::O0);
    let against: Vec<(OptLevel, Vec<Observed>)> = AGAINST_THE_FLOOR
        .iter()
        .map(|&level| (level, observe(t, level)))
        .collect();
    classify(&t.name, &floor, &against)
}

/// The whole decision, over observations already taken.
///
/// Separate from the running so it can be tested on answers no sample exhibits
/// on demand, such as a level disagreeing with itself. A level must agree with
/// *itself* before it is compared to another (see the module doc).
fn classify(name: &str, floor: &[Observed], against: &[(OptLevel, Vec<Observed>)]) -> Verdict {
    let unstable: Vec<String> = std::iter::once((OptLevel::O0, floor))
        .chain(
            against
                .iter()
                .map(|(level, runs)| (*level, runs.as_slice())),
        )
        .filter(|entry| distinct(entry.1).len() > 1)
        .map(|(level, runs)| format!("    {:?}: {}", level, render_runs(runs)))
        .collect();
    if !unstable.is_empty() {
        return Verdict::NonDeterministic(format!(
            "  {} — {} run(s) per level, and no two alike:\n{}",
            name,
            RUNS_PER_LEVEL,
            unstable.join("\n")
        ));
    }

    // Against the **floor**, the configuration the others claim to preserve,
    // not pairwise: a chain says nothing about whether its two ends agree.
    let diverged: Vec<String> = against
        .iter()
        .filter_map(|(level, runs)| {
            if floor == runs.as_slice() {
                return None;
            }
            Some(format!(
                "  {}\n    -O0: {}\n    {:?}: {}",
                name,
                render_runs(floor),
                level,
                render_runs(runs),
            ))
        })
        .collect();
    if diverged.is_empty() {
        Verdict::Agrees
    } else {
        Verdict::Diverges(diverged.join("\n"))
    }
}

/// Render a byte stream for a failure report: lossy UTF-8, truncated, because a
/// sample that prints a megabyte would otherwise bury the one line that differs.
///
/// `LIMIT` counts **characters**: a byte cut would panic inside a multi-byte
/// character.
fn render(bytes: &[u8]) -> String {
    const LIMIT: usize = 400;
    let text = String::from_utf8_lossy(bytes);
    if text.chars().count() <= LIMIT {
        text.into_owned()
    } else {
        let head: String = text.chars().take(LIMIT).collect();
        format!("{}… ({} bytes total)", head, bytes.len())
    }
}

/// Every runnable sample must behave identically at the floor and at the
/// default level.
#[test]
#[ignore = "whole-corpus sweep: builds every sample at -O0, -O1 and -O2 and runs each three times; run with `cargo test -p axle_cli --test integration -- --ignored`"]
fn every_level_and_the_floor_produce_the_same_behaviour() {
    let samples_dir = workspace_root().join("tests/samples/compile_pass");
    let targets: Vec<Target> = collect_axle_files(&samples_dir)
        .into_iter()
        .filter_map(|path| {
            let source = fs::read_to_string(&path).ok()?;
            // The same header the run-only corpus selects on: a sample without
            // it declares no runtime behaviour to compare.
            expected_exit_code(&source)?;
            Some(Target {
                name: path
                    .strip_prefix(&samples_dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .to_string(),
                source,
                source_path: path.to_string_lossy().to_string(),
            })
        })
        .collect();

    assert!(
        !targets.is_empty(),
        "no `// EXPECTED_EXIT` sample found under {} — this guard would compare \
         nothing and pass vacuously",
        samples_dir.display()
    );
    live_log(&format!(
        "opt-floor equivalence: {} samples × {} levels × {} runs on {} workers",
        targets.len(),
        AGAINST_THE_FLOOR.len() + 1,
        RUNS_PER_LEVEL,
        worker_count()
    ));

    let mut nondeterministic: Vec<String> = Vec::new();
    let mut differences: Vec<String> = Vec::new();
    for verdict in parallel_map_self_bounded(&targets, verdict_for) {
        match verdict {
            Verdict::Agrees => {}
            Verdict::NonDeterministic(report) => nondeterministic.push(report),
            Verdict::Diverges(report) => differences.push(report),
        }
    }

    assert!(
        nondeterministic.is_empty(),
        "{} sample(s) answer differently from one run to the next at one and the \
         same optimisation level. Every level of these answered the same way within \
         itself and the levels were therefore not compared. Either the sample races \
         on a schedule it does not control, or the compiled code does — a double \
         free or a scheduler race in the compiler or runtime shows the same way; \
         rule out the second before rewriting the sample:\n{}",
        nondeterministic.len(),
        nondeterministic.join("\n")
    );

    assert!(
        differences.is_empty(),
        "{} sample(s) behave differently from the floor, each level answering \
         consistently. Either a transform or an LLVM pass miscompiles, or a pass \
         classified as optional is load-bearing and the floor is not a shippable \
         configuration:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

#[cfg(test)]
mod tests {
    use axle_codegen::OptLevel;

    use super::{classify, render, Observed, Verdict, RUNS_PER_LEVEL};

    /// A run-set in which every run answered `exit`.
    fn agreeing(exit: i32) -> Vec<Observed> {
        vec![
            Observed {
                exit: Some(exit),
                stdout: Vec::new(),
            };
            RUNS_PER_LEVEL
        ]
    }

    /// A run-set in which the first run answered `first` and the rest `rest` —
    /// one level disagreeing with itself.
    fn disagreeing(first: i32, rest: i32) -> Vec<Observed> {
        let mut runs = agreeing(rest);
        runs[0] = Observed {
            exit: Some(first),
            stdout: Vec::new(),
        };
        runs
    }

    fn classify_named(floor: &[Observed], against: &[(OptLevel, Vec<Observed>)]) -> Verdict {
        classify("sample.axle", floor, against)
    }

    #[test]
    fn test_opt_floor_a_sample_every_level_answers_alike_is_not_reported() {
        let verdict = classify_named(
            &agreeing(0),
            &[(OptLevel::O1, agreeing(0)), (OptLevel::O2, agreeing(0))],
        );
        assert!(matches!(verdict, Verdict::Agrees), "{verdict:?}");
    }

    /// The floor is measured like any other level: a sample unstable only at
    /// `-O0` is a sample defect, not a divergence between levels.
    #[test]
    fn test_opt_floor_an_unstable_floor_is_a_sample_defect() {
        let verdict = classify_named(
            &disagreeing(0, 3),
            &[(OptLevel::O1, agreeing(0)), (OptLevel::O2, agreeing(0))],
        );
        match &verdict {
            Verdict::NonDeterministic(report) => {
                assert!(report.contains("sample.axle"), "{report}");
                assert!(report.contains("O0"), "{report}");
            }
            other => panic!("expected a sample defect, got {other:?}"),
        }
    }

    /// A compared level is scanned for instability too, and the stable floor
    /// must not be named in its report.
    #[test]
    fn test_opt_floor_an_unstable_non_floor_level_is_a_sample_defect() {
        let verdict = classify_named(
            &agreeing(0),
            &[
                (OptLevel::O1, disagreeing(0, 3)),
                (OptLevel::O2, agreeing(0)),
            ],
        );
        match &verdict {
            Verdict::NonDeterministic(report) => {
                assert!(report.contains("O1"), "{report}");
                assert!(
                    !report.contains("O0"),
                    "a floor that answered the same thing every run was named \
                     in an instability report: {report}"
                );
            }
            other => panic!("expected a sample defect, got {other:?}"),
        }
    }

    /// A miscompile is *stable*, and a stable disagreement between levels is
    /// reported as one, naming the level that diverged and no other.
    #[test]
    fn test_opt_floor_a_stable_disagreement_is_still_reported_as_a_divergence() {
        let verdict = classify_named(
            &agreeing(0),
            &[(OptLevel::O1, agreeing(7)), (OptLevel::O2, agreeing(0))],
        );
        match verdict {
            Verdict::Diverges(report) => {
                assert!(report.contains("sample.axle"), "{report}");
                assert!(report.contains("O1"), "{report}");
                assert!(
                    !report.contains("O2"),
                    "a level that agreed with the floor was named as the one that \
                     diverged: {report}"
                );
            }
            other => {
                panic!("a stable disagreement between levels must still be reported, got {other:?}")
            }
        }
    }

    /// The same question for the upper level, so neither is asserted only
    /// through the other.
    #[test]
    fn test_opt_floor_a_divergence_at_the_highest_level_is_reported_at_that_level() {
        let verdict = classify_named(
            &agreeing(0),
            &[(OptLevel::O1, agreeing(0)), (OptLevel::O2, agreeing(7))],
        );
        match verdict {
            Verdict::Diverges(report) => {
                assert!(report.contains("sample.axle"), "{report}");
                assert!(report.contains("O2"), "{report}");
            }
            other => {
                panic!("a stable disagreement between levels must still be reported, got {other:?}")
            }
        }
    }

    /// A sample whose runs disagree *and* whose levels therefore differ is
    /// charged to the sample, never to a transform.
    #[test]
    fn test_opt_floor_a_sample_unstable_and_divergent_is_charged_to_the_sample() {
        let verdict = classify_named(
            &disagreeing(0, 3),
            &[(OptLevel::O1, agreeing(2)), (OptLevel::O2, agreeing(3))],
        );
        assert!(
            matches!(verdict, Verdict::NonDeterministic(_)),
            "an unstable sample was reported as a miscompile: {verdict:?}"
        );
    }

    /// A payload short enough to fit is reported whole — the case a truncation
    /// bug hides behind, since a cut that never runs cannot be seen to fail.
    #[test]
    fn test_opt_floor_render_keeps_a_short_payload_whole() {
        let rendered = render(b"exit 0");
        assert_eq!(rendered, "exit 0");
    }

    /// The cut lands **between characters**, not between bytes. One byte of
    /// ASCII then two-byte characters, so an even byte cut would fall inside
    /// one and panic.
    #[test]
    fn test_opt_floor_render_truncates_on_a_character_boundary() {
        let mut payload = vec![b'a'];
        payload.extend("é".repeat(600).as_bytes());

        let rendered = render(&payload);

        assert!(
            rendered.ends_with(&format!("… ({} bytes total)", payload.len())),
            "a truncated payload must say how much it hid: {rendered}"
        );
        assert!(
            rendered.chars().count() < payload.len(),
            "the report must be shorter than the payload it reports on: {rendered}"
        );
    }
}

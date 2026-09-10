//! One property: **every optimisation level produces programs that behave the
//! same.**
//!
//! # Why this is the expensive guard and worth its cost
//!
//! `-O0` runs none of the optional HIR transforms; `-O1` runs all fifteen. If a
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
//! differing exit code, which is exactly how the corpus catches those today.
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

use crate::parallel::{parallel_map, worker_count};
use crate::support::{
    collect_axle_files, compile_sample_to_exe_at, expected_exit_code, live_log,
    normalize_exit_code, workspace_root,
};

/// Per-run watchdog. Matches the run-only corpus's ceiling and for the same
/// reason: a deadlocking `spawn` / `await` sample would otherwise freeze its
/// worker forever, while a merely contended host can legitimately take far
/// longer than a sample's own runtime.
const RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The levels held against the floor. `-O1` is the default and covers the HIR
/// transforms; `-O2` is the first level that runs LLVM's own pipeline, and
/// carries `-O3` with it — the two differ in how hard LLVM tries, not in which
/// guarantees it may break, so paying for a third build buys a smaller
/// increment than the first two and the same failure class.
const AGAINST_THE_FLOOR: [OptLevel; 2] = [OptLevel::O1, OptLevel::O2];

/// One sample to build at each level, materialised once so a worker never
/// re-reads the file.
struct Target {
    name: String,
    source: String,
    source_path: String,
}

/// What one build of one sample did.
struct Observed {
    exit: Option<i32>,
    stdout: Vec<u8>,
}

/// Compile `t` at `opt`, run it under the watchdog, and report what a caller of
/// the program would see.
///
/// A timeout reports `exit: None`, which differs from every real exit code — so
/// a transform that turns a terminating program into a hanging one (or the
/// reverse) is a difference rather than a hung suite.
fn observe(t: &Target, opt: OptLevel) -> Observed {
    use std::process::{Command, Stdio};

    let exe = compile_sample_to_exe_at(&t.name, &t.source, &t.source_path, opt);
    let mut child = match Command::new(exe.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => panic!("failed to spawn {} at {:?}: {}", t.name, opt, e),
    };
    let deadline = std::time::Instant::now() + RUN_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Observed {
                        exit: None,
                        stdout: Vec::new(),
                    };
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => panic!("wait {} at {:?}: {}", t.name, opt, e),
        }
    }
    let out = child
        .wait_with_output()
        .unwrap_or_else(|e| panic!("wait_with_output {} at {:?}: {}", t.name, opt, e));
    Observed {
        exit: normalize_exit_code(out.status.code()),
        stdout: out.stdout,
    }
}

/// Render a byte stream for a failure report: lossy UTF-8, truncated, because a
/// sample that prints a megabyte would otherwise bury the one line that differs.
fn render(bytes: &[u8]) -> String {
    const LIMIT: usize = 400;
    let text = String::from_utf8_lossy(bytes);
    if text.len() <= LIMIT {
        text.into_owned()
    } else {
        format!("{}… ({} bytes total)", &text[..LIMIT], bytes.len())
    }
}

/// Every runnable sample must behave identically at the floor and at the
/// default level.
#[test]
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
        "opt-floor equivalence: {} samples × {} levels on {} workers",
        targets.len(),
        AGAINST_THE_FLOOR.len() + 1,
        worker_count()
    ));

    let differences: Vec<String> = parallel_map(&targets, |t| {
        let floor = observe(t, OptLevel::O0);
        // Every level is compared against the **floor**, not against the one
        // below it: a chain of pairwise comparisons reports the first step that
        // diverges and says nothing about whether the two ends agree, and the
        // floor is the configuration the other two are claiming to preserve.
        let diverged: Vec<String> = AGAINST_THE_FLOOR
            .iter()
            .filter_map(|&level| {
                let observed = observe(t, level);
                if floor.exit == observed.exit && floor.stdout == observed.stdout {
                    return None;
                }
                Some(format!(
                    "  {}\n    -O0: exit {:?}\n    {:?}: exit {:?}\n    -O0 stdout: {}\n    {:?} stdout: {}",
                    t.name,
                    floor.exit,
                    level,
                    observed.exit,
                    render(&floor.stdout),
                    level,
                    render(&observed.stdout),
                ))
            })
            .collect();
        (!diverged.is_empty()).then(|| diverged.join("\n"))
    })
    .into_iter()
    .flatten()
    .collect();

    assert!(
        differences.is_empty(),
        "{} sample(s) behave differently from the floor. Either a transform or an \
         LLVM pass miscompiles, or a pass classified as optional is load-bearing and \
         the floor is not a shippable configuration:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

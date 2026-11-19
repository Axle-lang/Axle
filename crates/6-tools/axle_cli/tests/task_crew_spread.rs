//! Where a group of spawned tasks runs — checked against what the programs
//! themselves print.
//!
//! The corpus harness compares an **exit code**, and these claims are about
//! where the tasks *ran*, which no exit code shows:
//!
//! - a crew of tasks that park at once lands on one carrier each (a task is
//!   placed once, so a shared carrier would serialise them for good);
//! - a burst of tasks that compute runs at once (each publish wakes one
//!   carrier, and all waking the same one would serialise the burst).
//!
//! The pool is fixed at five carriers so the answer does not depend on the
//! host, and each program runs several times: placement is a race between
//! waking carriers. The same race is why the exact count is asserted only under
//! [`PLACEMENT_GATE`] — on a loaded host a carrier wakes late. Every run is held
//! to what the schedule cannot change: finished under the watchdog, exited 0,
//! and reported no more than the group.

use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{self, SystemTime};
use std::{env, fs};

use axle_cli::pipeline::{compile_to_binary_with_opts, PipelineOptions};
use axle_common::abi::runtime_env;

use run::{run_under_watchdog_with_env, RunOutcome, RUN_TIMEOUT};
use scratch::ScratchExe;

/// Joined to the clock in a scratch name: two tests of one process can read the
/// same nanosecond, and would then write and read each other's file.
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

// Shared with the corpus harness. Each of the two files carries items the other
// harnesses use and this one does not.
#[allow(dead_code)]
#[path = "integration/parallel.rs"]
mod parallel;
#[allow(dead_code)]
#[path = "integration/run.rs"]
mod run;
#[path = "integration/scratch.rs"]
mod scratch;

/// Setting this to a non-empty value asserts that the group landed on one
/// carrier per task, which holds on a quiet machine.
const PLACEMENT_GATE: &str = "AXLE_ASSERT_TASK_PLACEMENT";

/// How many tasks each sample starts.
const GROUP: usize = 4;

/// Carriers the pool runs: the caller plus one per task.
const CARRIERS: &str = "5";

/// Runs of each program.
const RUNS: usize = 5;

fn sample(name: &str) -> (String, PathBuf) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .expect("the crate sits three deep under the workspace root")
        .join("tests/samples/compile_pass/concurrency")
        .join(name);
    let src = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("sample {} is readable: {e}", path.display()));
    (src, path)
}

fn scratch_path(stem: &str) -> PathBuf {
    let dir = env::temp_dir().join("axle_task_crew_spread");
    let _ = fs::create_dir_all(&dir);
    let nanos = SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{nanos}_{sequence}");
    dir.join(format!("{stem}_{}_{}.exe", process::id(), nonce))
}

/// The sample compiled to a scratch binary.
fn build(name: &str) -> ScratchExe {
    let (src, path) = sample(name);
    let exe = ScratchExe::new(scratch_path(name.trim_end_matches(".axle")));
    compile_to_binary_with_opts(
        &src,
        &path.to_string_lossy(),
        &exe.path().to_string_lossy(),
        PipelineOptions::default(),
    )
    .unwrap_or_else(|_| panic!("compiling {name} to a binary"));
    exe
}

/// The count the program printed after `label`, and its exit code. A run that
/// outlives the watchdog is a failure of its own, not a missing count.
fn run_once(exe: &Path, label: &str) -> (Option<usize>, Option<i32>) {
    let outcome =
        run_under_watchdog_with_env(exe, RUN_TIMEOUT, &[(runtime_env::CARRIERS_ENV, CARRIERS)]);
    let RunOutcome::Exited { code, stdout, .. } = outcome else {
        panic!(
            "{} was still running after {}s: a hang, not a placement",
            exe.display(),
            RUN_TIMEOUT.as_secs()
        );
    };
    let text = String::from_utf8_lossy(&stdout);
    let count = text
        .lines()
        .find_map(|line| line.trim().strip_prefix(label))
        .and_then(|count| count.trim().parse().ok());
    (count, code)
}

/// Run the program [`RUNS`] times and hold each run to its schedule-free
/// claims; the placement claim itself rides [`PLACEMENT_GATE`].
fn check_runs(exe: &Path, label: &str, claim: &str) {
    let placement_asserted = env::var_os(PLACEMENT_GATE).is_some_and(|v| !v.is_empty());
    for run in 0..RUNS {
        let (count, code) = run_once(exe, label);
        assert_eq!(code, Some(0), "run {run}: the sample ran to its end");
        let Some(count) = count else {
            panic!("run {run}: the sample printed no `{label}` line");
        };
        assert!(
            count <= GROUP,
            "run {run}: a count of {count} cannot come from {GROUP} tasks"
        );
        if placement_asserted {
            assert_eq!(count, GROUP, "run {run}: {claim}");
        }
    }
}

/// Every run finishes, exits 0 and reports a spread no wider than the crew;
/// that the crew landed on one carrier per task is asserted under
/// [`PLACEMENT_GATE`] alone.
#[test]
fn test_task_crew_sample_finishes_with_a_spread_bounded_by_the_crew() {
    // The sample reads an OS thread id through a per-platform declaration.
    if !cfg!(any(windows, target_os = "linux")) {
        return;
    }
    let exe = build("task_crew_spreads.axle");
    check_runs(
        exe.path(),
        "distinct ",
        "workers that park at once must start on one carrier each",
    );
}

/// Every run finishes, exits 0 and reports an overlap no wider than the
/// burst; that the whole burst ran at once is asserted under
/// [`PLACEMENT_GATE`] alone.
#[test]
fn test_task_burst_sample_finishes_with_an_overlap_bounded_by_the_burst() {
    let exe = build("task_burst_runs_at_once.axle");
    check_runs(
        exe.path(),
        "together ",
        "every task of the burst must see the others start — fewer means the burst \
         ran on fewer carriers than it had tasks",
    );
}

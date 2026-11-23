//! Regression net over the emitted IR of every shipped benchmark.
//!
//! A pass that stops proving a fact leaves the program correct and slower, so no
//! behavioural test notices: a bounds trap comes back, a fold is lost, an
//! inlined body grows. Both show in the module text, and the table in
//! [`super::ir_floor_table`] is the floor they are held to, in both directions:
//! a figure above the floor is a regression, a figure below it is an
//! improvement the table must record, or the next regression hides inside the
//! gap. Traps are compared exactly; instructions get a small allowance because
//! LLVM's own heuristics move a handful of instructions across unrelated edits.
//!
//! Every benchmark is emitted with the runtime's native leaves kept as calls
//! (`emit_ir_portable`). An optimised host build folds them into the
//! benchmark's own functions, and they are IR compiled for the machine that
//! built the compiler, so the same benchmark would be a different module on
//! Windows and on Linux. Without them the module holds only what Axle emitted,
//! and the one table holds on every host.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use axle_codegen::OptLevel;

use super::ir_counts::IrCounts;
use super::ir_floor_table::{Budget, Level, BUDGETS};
use super::support::{collect_axle_files, emit_ir_portable, workspace_root};

/// Allowance on the instruction count, as a percentage of the floor.
const INSTRUCTION_SLACK_PERCENT: usize = 2;
/// Allowance floor, so a small row is not held to an exact count.
const INSTRUCTION_SLACK_MIN: usize = 2;
/// Distance below the floor, as a percentage, past which the table is stale.
const INSTRUCTION_RATCHET_PERCENT: usize = 5;

const RATCHET_HINT: &str = "improvement: lower the floor in ir_floor_table.rs";

/// Benchmark file stem -> every `.axle` file carrying it under `tests/bench`.
fn bench_files() -> &'static BTreeMap<String, Vec<PathBuf>> {
    static FILES: OnceLock<BTreeMap<String, Vec<PathBuf>>> = OnceLock::new();
    FILES.get_or_init(|| {
        let mut by_stem: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for path in collect_axle_files(&workspace_root().join("tests/bench")) {
            if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                by_stem.entry(stem.to_owned()).or_default().push(path);
            }
        }
        by_stem
    })
}

/// The one `.axle` file under `tests/bench` whose stem is `bench`.
pub(super) fn bench_path(bench: &str) -> Result<&'static PathBuf, String> {
    match bench_files().get(bench).map(Vec::as_slice) {
        Some([only]) => Ok(only),
        Some(many) => Err(format!(
            "benchmark `{bench}` is ambiguous: {} files carry that stem",
            many.len()
        )),
        None => Err(format!("benchmark `{bench}` not found under tests/bench")),
    }
}

fn measure(bench: &str, opt: OptLevel) -> Result<IrCounts, String> {
    let ir = emit_ir_portable(bench_path(bench)?, opt).map_err(|e| format!("emit failed: {e}"))?;
    Ok(IrCounts::of(&ir))
}

/// One benchmark measured at both levels, computed once for every test.
struct Measured {
    bench: &'static str,
    o1: Result<IrCounts, String>,
    o2: Result<IrCounts, String>,
}

fn measurements() -> &'static [Measured] {
    static MEASURED: OnceLock<Vec<Measured>> = OnceLock::new();
    MEASURED.get_or_init(|| {
        BUDGETS
            .iter()
            .map(|budget| Measured {
                bench: budget.bench,
                o1: measure(budget.bench, OptLevel::O1),
                o2: measure(budget.bench, OptLevel::O2),
            })
            .collect()
    })
}

fn judge(bench: &str, label: &str, floor: &Level, counts: &IrCounts) -> Vec<String> {
    let mut problems = Vec::new();
    if counts.traps > floor.traps {
        problems.push(format!(
            "{bench} {label}: {} bounds traps, floor {}",
            counts.traps, floor.traps
        ));
    } else if counts.traps < floor.traps {
        problems.push(format!(
            "{bench} {label}: {} bounds traps, floor {}; {RATCHET_HINT}",
            counts.traps, floor.traps
        ));
    }
    let slack = (floor.instructions * INSTRUCTION_SLACK_PERCENT / 100).max(INSTRUCTION_SLACK_MIN);
    let ratchet = slack.max(floor.instructions * INSTRUCTION_RATCHET_PERCENT / 100);
    if counts.instructions > floor.instructions + slack {
        problems.push(format!(
            "{bench} {label}: {} instructions, floor {} (+{slack})",
            counts.instructions, floor.instructions
        ));
    } else if counts.instructions + ratchet < floor.instructions {
        problems.push(format!(
            "{bench} {label}: {} instructions, floor {}; {RATCHET_HINT}",
            counts.instructions, floor.instructions
        ));
    }
    problems
}

/// Where one optimisation level keeps its floor and its measurement.
struct LevelView {
    label: &'static str,
    floor: fn(&Budget) -> &Level,
    measured: fn(&Measured) -> &Result<IrCounts, String>,
}

fn held_to_floor(view: &LevelView) -> Vec<String> {
    let label = view.label;
    measurements()
        .iter()
        .zip(BUDGETS)
        .flat_map(|(measured, budget)| match (view.measured)(measured) {
            Ok(counts) => judge(measured.bench, label, (view.floor)(budget), counts),
            Err(e) => vec![format!("{} {label}: {e}", measured.bench)],
        })
        .collect()
}

#[test]
fn test_bench_ir_o1_stays_at_the_floor() {
    let problems = held_to_floor(&LevelView {
        label: "O1",
        floor: |b| &b.o1,
        measured: |m| &m.o1,
    });
    assert!(
        problems.is_empty(),
        "IR floor moved:\n{}",
        problems.join("\n")
    );
}

/// Windows only: at O2 the inliner reaches the runtime bitcode, compiled for
/// the build host, so a Linux host's O2 figures are not this table's.
#[cfg(windows)]
#[test]
fn test_bench_ir_o2_stays_at_the_floor() {
    let problems = held_to_floor(&LevelView {
        label: "O2",
        floor: |b| &b.o2,
        measured: |m| &m.o2,
    });
    assert!(
        problems.is_empty(),
        "IR floor moved:\n{}",
        problems.join("\n")
    );
}

/// Benchmarks whose O2 build inlines `ArrayList.add` into several call sites that
/// O1 leaves as one out-of-line function. The append carries the range guard of
/// its unproven growth copy, so each inlined site clones one trap that O1 holds
/// once.
const INLINED_APPEND_CLONES_ITS_COPY_GUARD: &[&str] = &["graph_bfs_hashset"];

/// Benchmarks whose O2 build duplicates a region of one function that O1 keeps
/// single: LLVM's loop transformations copy the body, the float-to-index
/// conversion with it, and every copy keeps the bounds guard of the access it
/// carries. The guards are the same proofs left open, counted once per copy.
const DUPLICATED_REGION_CLONES_ITS_GUARDS: &[&str] = &["sparse_fill"];

/// Benchmarks whose O2 build inlines a small helper into each of its call sites
/// where O1's cost model keeps it out of line. The helper's bounds guards read a
/// header length O2 cannot forward from the allocation, so each inlined copy
/// keeps the guards O1 holds once.
const INLINED_HELPER_CLONES_ITS_GUARDS: &[&str] = &["bicubic_sample"];

#[test]
fn test_bench_ir_traps_never_grow_from_o1_to_o2() {
    let problems: Vec<String> = measurements()
        .iter()
        .filter(|m| !INLINED_APPEND_CLONES_ITS_COPY_GUARD.contains(&m.bench))
        .filter(|m| !DUPLICATED_REGION_CLONES_ITS_GUARDS.contains(&m.bench))
        .filter(|m| !INLINED_HELPER_CLONES_ITS_GUARDS.contains(&m.bench))
        .filter_map(|m| match (&m.o1, &m.o2) {
            (Ok(o1), Ok(o2)) if o2.traps > o1.traps => Some(format!(
                "{}: {} traps at O2 against {} at O1",
                m.bench, o2.traps, o1.traps
            )),
            _ => None,
        })
        .collect();
    assert!(
        problems.is_empty(),
        "O2 kept more traps than O1:\n{}",
        problems.join("\n")
    );
}

#[test]
fn test_floor_table_names_every_bench_exactly_once() {
    let mut problems = Vec::new();
    let mut rows: BTreeMap<&str, usize> = BTreeMap::new();
    for budget in BUDGETS {
        *rows.entry(budget.bench).or_default() += 1;
        if let Err(e) = bench_path(budget.bench) {
            problems.push(e);
        }
    }
    problems.extend(
        rows.iter()
            .filter(|(_, rows)| **rows > 1)
            .map(|(bench, rows)| format!("`{bench}` has {rows} rows in the table")),
    );
    problems.extend(
        bench_files()
            .keys()
            .filter(|stem| !rows.contains_key(stem.as_str()))
            .map(|stem| format!("benchmark `{stem}` has no row in the table")),
    );
    assert!(
        problems.is_empty(),
        "floor table and tests/bench disagree:\n{}",
        problems.join("\n")
    );
}

#[test]
fn test_floor_judge_flags_regression_and_stale_floor() {
    let floor = Level {
        traps: 2,
        instructions: 100,
    };
    let at = |traps, instructions| IrCounts {
        traps,
        instructions,
    };
    assert!(judge("b", "O1", &floor, &at(2, 102)).is_empty());
    assert!(judge("b", "O1", &floor, &at(2, 95)).is_empty());
    assert_eq!(judge("b", "O1", &floor, &at(3, 100)).len(), 1);
    assert!(judge("b", "O1", &floor, &at(1, 100))[0].contains(RATCHET_HINT));
    assert_eq!(judge("b", "O1", &floor, &at(2, 103)).len(), 1);
    assert!(judge("b", "O1", &floor, &at(2, 94))[0].contains(RATCHET_HINT));
}

#[test]
fn test_floor_judge_keeps_a_two_instruction_slack_on_small_rows() {
    let floor = Level {
        traps: 0,
        instructions: 19,
    };
    let at = |instructions| IrCounts {
        traps: 0,
        instructions,
    };
    assert!(judge("b", "O1", &floor, &at(21)).is_empty());
    assert_eq!(judge("b", "O1", &floor, &at(22)).len(), 1);
}

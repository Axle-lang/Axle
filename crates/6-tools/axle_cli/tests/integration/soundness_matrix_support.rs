//! The harness the soundness matrices share: a prelude of counting classes and
//! one assertion that holds a scenario to its value, its drop count and its
//! allocation balance.
//!
//! A scenario is `fn scenario(log : Shared<Log>) : i32`, free to declare the
//! classes, traits and helpers it needs above it. `main` runs it and exits with
//! the log's count minus the expected count, plus a fixed penalty when the
//! returned value is not the expected one. A use-after-free reads garbage and
//! trips the value check, a skipped `drop()` and a repeated one move the count,
//! and a leak or a double release unbalances the allocation tally.
//!
//! The tally is taken at `O0`, where it is the release plan sema and codegen
//! wrote; the same program is run again at `O2`, where only the exit code is
//! asked, because the optimiser may drop an allocation nothing reads along with
//! its release.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, tally_at, AllocCounter};

/// What a scenario must produce.
pub(super) struct Expect {
    /// The final value of the log: the number of `Node` drops, or the digits a
    /// run of `Tag` drops spells.
    pub drops: i32,
    /// The value `scenario` returns, computed from live data so a read of a
    /// released object corrupts it.
    pub value: i32,
}

/// Added to the exit code when the returned value is wrong, so a wrong value
/// cannot cancel against a wrong drop count.
const VALUE_MISMATCH_PENALTY: i32 = 1000;

/// The classes every scenario counts through.
///
/// A `Node`'s `drop()` adds one to the log; a `Tag`'s appends its digit
/// (`n * 10 + v`), so a sequence of `Tag` destructions reads as one number and
/// a reordering changes it.
const PRELUDE: &str = r#"class Log { pub n : i32 = 0; }

class Node {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}

class Tag {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n * 10 + self.v; }
}
"#;

/// `scenario` wrapped in the prelude and a `main` that folds both checks into
/// the exit code.
fn program(expect: &Expect, scenario: &str) -> String {
    let Expect { drops, value } = expect;
    let log = super::arena_matrix_support::scenario_argument(scenario);
    format!(
        "{PRELUDE}
{scenario}

fn main() : i32 {{
    let log : Shared<Log> = share new Log();
    let value : i32 = scenario({log});
    var bad : i32 = 0;
    if (value != {value}) {{ bad = {VALUE_MISMATCH_PENALTY}; }}
    return (log.n - {drops}) + bad;
}}
"
    )
}

/// Run `scenario` and require its value, its drop count and a balanced
/// allocation tally at `O0`, and the same exit code at `O2`.
pub(super) fn assert_sound(tag: &str, expect: Expect, scenario: &str) {
    let source = program(&expect, scenario);
    let (allocs, frees) = tally_at(&source, tag, OptLevel::O0);
    assert_eq!(
        allocs, frees,
        "{tag}: {allocs} allocations, {frees} releases at O0"
    );
    let (code, stderr) =
        build_source_and_run_at(&source, AllocCounter::Uncounted, tag, OptLevel::O2);
    assert_eq!(
        code,
        Some(0),
        "{tag}: at O2 the value or the drop count is off\n{stderr}"
    );
}

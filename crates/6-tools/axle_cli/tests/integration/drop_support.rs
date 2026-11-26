//! The harness the drop and release tests share: a prelude of counting
//! classes, the program shape every scenario runs in, and the one assertion.
//!
//! A scenario is a function `scenario(log : Shared<Log>) : void`. `main` runs it
//! and exits with the log's count minus the count the test expects, so a
//! missing or a repeated `drop()` is a non-zero exit. The same program is then
//! held to as many releases as allocations.
//!
//! Counted at `O0`, where the tally is the release plan sema and codegen wrote;
//! run again at `O2`, where only the exit code is asked, because the optimiser
//! may drop an allocation nothing reads along with its release.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, tally_at, AllocCounter};

/// The classes every scenario counts through.
///
/// `Log` is the shared counter. A `Node`'s `drop()` adds one to it; a `Tag`'s
/// appends its digit (`n * 10 + v`), so a sequence of `Tag` destructions reads
/// as one number and a reordering changes it.
const PRELUDE: &str = "class Log { pub n : i32 = 0; }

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
";

/// `scenario` wrapped in the prelude and a `main` exiting `log.n - expected`.
fn program(expected: i32, scenario: &str) -> String {
    let log = super::arena_matrix_support::scenario_argument(scenario);
    format!(
        "{PRELUDE}
{scenario}

fn main() : i32 {{
    let log : Shared<Log> = share new Log();
    scenario({log});
    return log.n - {expected};
}}
"
    )
}

/// Run `scenario` and require the log to read `expected`, with every allocation
/// released, at `O0`; and the same count at `O2`.
pub(super) fn assert_drop_count(tag: &str, expected: i32, scenario: &str) {
    let source = program(expected, scenario);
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
        "{tag}: at O2 the log is off by the exit code\n{stderr}"
    );
}

/// Run `scenario` and require the log to read `expected` at `O0` and at `O2`,
/// without requiring every allocation released.
///
/// For a shape whose release is withheld by design: the value is left to a
/// name the compiler cannot prove owns it, and the assertion that matters is
/// that no destructor runs twice.
pub(super) fn assert_drop_count_withheld(tag: &str, expected: i32, scenario: &str) {
    let source = program(expected, scenario);
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(&source, AllocCounter::Uncounted, tag, level);
        assert_eq!(
            code,
            Some(0),
            "{tag}: at {level:?} the log is off by the exit code\n{stderr}"
        );
    }
}

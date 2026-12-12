//! Shared plumbing of the tier-matrix tests.
//!
//! Every scenario in the matrix is one small Axle program compiled and run end
//! to end. This module holds what the scenarios share: the counting prelude,
//! the program shape a scenario runs in, the balance reading over the
//! allocator tally, and an IR reader that takes source text.
//!
//! **Two readings, two levels.** The release plan is read at `O0`, where only
//! the compiler has acted on the allocations. The answer is read again at `O2`,
//! where the optimiser may delete an allocation nothing observes together with
//! its release, so only the exit code is asked there. The tier a site was given
//! is read off the module codegen emitted, before the pass pipeline folds a
//! slot or a call away.
//!
//! The tally cannot see a wrong tier: a block that went to the heap instead of
//! the frame, or through `free` instead of the huge-tier dispatcher, balances
//! and answers the same. That is why a scenario whose subject is a tier reads
//! the IR as well as the counter.

use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs, process};

use axle_cli::pipeline::{compile_emit_with_opts, EmitKind, PipelineOptions};
use axle_common::abi::alloc_report::{ALLOCS, FREES};
use axle_common::abi::symbol;

use axle_codegen::OptLevel;
use axle_codegen_lowering::labels;

use super::alloc_stats::{build_source_and_run_at, field, is_tally_line, AllocCounter};
use super::support::{call_needle, function_body, workspace_root};

/// The level the emitted module is read at: low enough that the cost-model
/// inliner has not folded a probe function into its caller, high enough that
/// the mandatory sema passes (escape, routing, drop insertion) have all run.
const IR_LEVEL: OptLevel = OptLevel::O1;

/// The classes every counted scenario logs through.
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

/// `scenario` wrapped in the prelude and a `main` that exits with the log's
/// count minus `expected`, so a missing or a repeated `drop()` is a non-zero
/// exit.
pub(super) fn counted_source(expected: i32, scenario: &str) -> String {
    let log = super::arena_matrix_support::scenario_argument(scenario);
    let main = format!(
        "
fn main() : i32 {{
    let log : Shared<Log> = share new Log();
    scenario({log});
    return log.n - {expected};
}}
"
    );
    [PRELUDE, scenario, main.as_str()].concat()
}

/// Run `scenario` under [`counted_source`] and require the log to read
/// `expected`, with every allocation released at `O0` and at least `floor`
/// allocations made, and the same count at `O2`.
///
/// `floor` is the non-vacuity half: a scenario whose allocations were all
/// deleted would balance trivially, so each test states how many blocks the
/// compiler must have asked the allocator for.
pub(super) fn assert_counted(tag: &str, expected: i32, scenario: &str, floor: u64) {
    assert_balanced(tag, &counted_source(expected, scenario), 0, floor);
}

/// Build `source` with the allocation counter at `O0`, require `expected_exit`,
/// at least `floor` allocations and as many releases as allocations; then run
/// it at `O2` and require the same exit code.
pub(super) fn assert_balanced(tag: &str, source: &str, expected_exit: i32, floor: u64) {
    let (allocs, frees) = plan_tally(tag, source, expected_exit);
    assert!(
        allocs >= floor,
        "{tag}: {allocs} allocations, the scenario owes at least {floor}"
    );
    assert_eq!(
        frees, allocs,
        "{tag}: {allocs} allocations against {frees} releases at O0"
    );
    assert_exit_at_o2(tag, source, expected_exit);
}

/// [`assert_balanced`] for a shape whose payload storage is allowed to leak:
/// at least `floor` allocations, never more releases than allocations, and at
/// least one release, so the buffer itself provably went back.
pub(super) fn assert_released_at_most_once(
    tag: &str,
    source: &str,
    expected_exit: i32,
    floor: u64,
) {
    let (allocs, frees) = plan_tally(tag, source, expected_exit);
    assert!(
        allocs >= floor,
        "{tag}: {allocs} allocations, the scenario owes at least {floor}"
    );
    assert!(
        frees <= allocs,
        "{tag}: {frees} releases against {allocs} allocations, a block went back twice"
    );
    assert!(frees >= 1, "{tag}: nothing was released at O0");
    assert_exit_at_o2(tag, source, expected_exit);
}

/// The `(allocations, releases)` tally of `source` at `O0`, after requiring the
/// exit code the program computes.
fn plan_tally(tag: &str, source: &str, expected_exit: i32) -> (u64, u64) {
    let (code, stderr) = build_source_and_run_at(source, AllocCounter::Counted, tag, OptLevel::O0);
    assert_eq!(
        code,
        Some(expected_exit),
        "{tag}: exit code at O0\n{stderr}"
    );
    let report = stderr
        .lines()
        .find(|line| is_tally_line(line))
        .unwrap_or_else(|| panic!("{tag}: no tally on stderr:\n{stderr}"));
    (field(report, ALLOCS), field(report, FREES))
}

fn assert_exit_at_o2(tag: &str, source: &str, expected_exit: i32) {
    let (code, stderr) =
        build_source_and_run_at(source, AllocCounter::Uncounted, tag, OptLevel::O2);
    assert_eq!(
        code,
        Some(expected_exit),
        "{tag}: exit code at O2\n{stderr}"
    );
}

/// A module as codegen emitted it, before the pass pipeline.
pub(super) struct EmittedModule {
    text: String,
}

impl EmittedModule {
    /// Compile `source` to raw LLVM text.
    ///
    /// The scratch file carries the process id and a serial so concurrent
    /// tests never read each other's module.
    pub(super) fn emit(source: &str, tag: &str) -> Self {
        static EMIT_SERIAL: AtomicU64 = AtomicU64::new(0);
        let out_dir = env::temp_dir().join("axle_tier_matrix");
        fs::create_dir_all(&out_dir).expect("the scratch directory is creatable");
        let serial = EMIT_SERIAL.fetch_add(1, Ordering::Relaxed);
        let out = out_dir.join(format!("{tag}_{}_{serial}.ll", process::id()));
        let source_name = workspace_root().join("tests/tier_matrix.axle");
        let opts = PipelineOptions {
            opt_level: IR_LEVEL,
            ..Default::default()
        };
        compile_emit_with_opts(
            source,
            &source_name.to_string_lossy(),
            &out.to_string_lossy(),
            EmitKind::LlvmRaw,
            opts,
        )
        .unwrap_or_else(|_| panic!("{tag}: the program must compile"));
        let text = fs::read_to_string(&out).expect("the emitted module is readable");
        fs::remove_file(&out).expect("the scratch module is removable");
        EmittedModule { text }
    }

    /// The function the module defines under `name`.
    pub(super) fn function<'a>(&'a self, name: &'a str) -> FunctionIr<'a> {
        FunctionIr {
            name,
            body: function_body(&self.text, name),
        }
    }

    /// `true` when any function of the module calls `callee`.
    pub(super) fn calls(&self, callee: &str) -> bool {
        self.text
            .lines()
            .any(|line| line.contains("call ") && line.contains(&call_needle(callee)))
    }
}

/// One function of an [`EmittedModule`], read for the allocator calls and the
/// frame slots it holds.
pub(super) struct FunctionIr<'a> {
    name: &'a str,
    body: &'a str,
}

/// `true` for an entry-block slot a tier decision reserved: an object's or a
/// frame buffer's.
fn is_tier_slot(line: &str) -> bool {
    (line.contains(labels::LL_STACK_ALLOC) || line.contains(labels::LL_FRAME_ARRAY_REGION))
        && line.contains(" = alloca ")
}

/// `true` for a basic-block label line (`entry:`), never a `define` or the
/// closing brace.
fn is_block_label(line: &str) -> bool {
    !line.starts_with(char::is_whitespace) && !line.starts_with('}') && line.contains(':')
}

impl FunctionIr<'_> {
    fn slot_count(&self, label: &str) -> usize {
        self.body
            .lines()
            .filter(|line| line.contains(label) && line.contains(" = alloca "))
            .count()
    }

    /// `true` when the body calls `callee`; the `declare` of it elsewhere in
    /// the module is not a site.
    pub(super) fn calls(&self, callee: &str) -> bool {
        self.body
            .lines()
            .any(|line| line.contains("call ") && line.contains(&call_needle(callee)))
    }

    /// Require a call to `callee`.
    pub(super) fn assert_calls(&self, callee: &str, why: &str) {
        assert!(
            self.calls(callee),
            "`{}` must call `{callee}`: {why}\n{}",
            self.name,
            self.body
        );
    }

    /// Require no call to `callee`.
    pub(super) fn assert_never_calls(&self, callee: &str, why: &str) {
        assert!(
            !self.calls(callee),
            "`{}` must not call `{callee}`: {why}\n{}",
            self.name,
            self.body
        );
    }

    /// Require that no allocator entry of any tier, allocating or releasing,
    /// is called.
    pub(super) fn assert_reaches_no_allocator(&self, why: &str) {
        for callee in [
            symbol::MALLOC,
            symbol::CALLOC,
            symbol::HUGE_ALLOC,
            symbol::HUGE_CALLOC,
            symbol::FREE,
            symbol::HUGE_FREE,
        ] {
            self.assert_never_calls(callee, why);
        }
    }

    /// Require `malloc` or `calloc`, the libc tier.
    pub(super) fn assert_allocates_from_libc(&self, why: &str) {
        assert!(
            self.calls(symbol::MALLOC) || self.calls(symbol::CALLOC),
            "`{}` must allocate from libc: {why}\n{}",
            self.name,
            self.body
        );
    }

    /// Require the huge tier's allocator, and no libc allocation beside it.
    pub(super) fn assert_allocates_from_huge_tier(&self, why: &str) {
        assert!(
            self.calls(symbol::HUGE_ALLOC) || self.calls(symbol::HUGE_CALLOC),
            "`{}` must allocate from the huge tier: {why}\n{}",
            self.name,
            self.body
        );
        self.assert_never_calls(symbol::MALLOC, why);
        self.assert_never_calls(symbol::CALLOC, why);
    }

    /// Require exactly `expected` stack slots for objects.
    pub(super) fn assert_object_slots(&self, expected: usize, why: &str) {
        let found = self.slot_count(labels::LL_STACK_ALLOC);
        assert_eq!(
            found, expected,
            "`{}` reserves {found} object slots, expected {expected}: {why}\n{}",
            self.name, self.body
        );
    }

    /// Require at least `least` stack slots for objects.
    pub(super) fn assert_object_slots_at_least(&self, least: usize, why: &str) {
        let found = self.slot_count(labels::LL_STACK_ALLOC);
        assert!(
            found >= least,
            "`{}` reserves {found} object slots, expected at least {least}: {why}\n{}",
            self.name,
            self.body
        );
    }

    /// Require exactly `expected` frame slots for `new T[k]` buffers.
    pub(super) fn assert_array_slots(&self, expected: usize, why: &str) {
        let found = self.slot_count(labels::LL_FRAME_ARRAY_REGION);
        assert_eq!(
            found, expected,
            "`{}` reserves {found} frame buffers, expected {expected}: {why}\n{}",
            self.name, self.body
        );
    }

    /// Require every tier slot to sit in the entry block, so one slot serves
    /// every iteration of a loop that declares into it.
    pub(super) fn assert_slots_in_entry_block(&self, why: &str) {
        let mut lines = self.body.lines().skip(1).peekable();
        if lines.peek().is_some_and(|line| is_block_label(line)) {
            lines.next();
        }
        let outside = lines
            .skip_while(|line| !is_block_label(line))
            .filter(|line| is_tier_slot(line))
            .count();
        assert_eq!(
            outside, 0,
            "`{}` reserves {outside} slots outside the entry block: {why}\n{}",
            self.name, self.body
        );
    }
}

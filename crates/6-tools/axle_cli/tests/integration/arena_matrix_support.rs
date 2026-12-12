//! The harness the arena matrix shares: running a program counted, reading the
//! emitted IR of a program given as text, and the scenario shape that counts
//! finalizers through a shared log.
//!
//! Three readings back every case, because each sees what the others cannot:
//!
//! - the exit code, which the program computes itself from values derived by
//!   hand, so a buffer served recycled memory or a rewind taken too early is a
//!   wrong number;
//! - the allocation tally at `O0`, where it is the release plan sema and codegen
//!   wrote. The arena is the runtime's own chunk pool and is invisible to it, so
//!   a placement that quietly falls back to the allocator shows as a tally that
//!   grows with the number of calls;
//! - the module as codegen emitted it, where the placement itself is named: a
//!   `%arena.` value and a mark, or an allocator call.
//!
//! A scenario with finalizers also states its premise: the function that owns the
//! objects must register them. Without that line, a program whose objects fell to
//! the stack would still print a digit sequence, and a test written for the
//! arena's LIFO drain would be red for a reason that is not the drain.

use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs, process};

use axle_cli::pipeline::{compile_emit_with_opts, EmitKind, PipelineOptions};
use axle_common::abi::symbol;

use axle_codegen::OptLevel;
use axle_codegen_lowering::labels;

use super::alloc_stats::{build_source_and_run_at, tally_at, AllocCounter};
use super::drop_support::assert_drop_count;
use super::support::{call_needle, function_body, workspace_root};

/// The exit code of a runtime abort: a refused count, a refused size, an
/// exhausted arena.
pub(super) const ABORT_EXIT_CODE: i32 = 1;

/// What a scenario adds to the log when a value it checked is wrong. Large
/// enough that no digit sequence a scenario writes reaches it, and not a
/// multiple of 256, so the byte a POSIX exit keeps is non-zero too.
pub(super) const VALUE_MISMATCH: i32 = 1_000_000;

/// The entries that hand storage out of the allocator.
const ALLOCATING_CALLS: [&str; 3] = [symbol::MALLOC, symbol::CALLOC, symbol::HUGE_ALLOC];

/// The entries that hand storage back to the allocator.
const RELEASING_CALLS: [&str; 2] = [symbol::FREE, symbol::HUGE_FREE];

/// The classes every finalizer scenario counts through: the same three the
/// drop harness declares, restated because that prelude is private to it and the
/// premise check needs the whole program as text.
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

/// Distinguishes the scratch IR files of concurrent emissions.
static EMIT_SERIAL: AtomicU64 = AtomicU64::new(0);

/// The module of `source` as codegen emitted it at `opt`, before the LLVM pass
/// pipeline: the level a placement is read at, since an optimiser pass can fold
/// an emitted bump or allocator call away.
pub(super) fn raw_ir_of(source: &str, tag: &str, opt: OptLevel) -> String {
    let serial = EMIT_SERIAL.fetch_add(1, Ordering::Relaxed);
    let out_dir = env::temp_dir().join("axle_arena_matrix");
    let _ = fs::create_dir_all(&out_dir);
    let out = out_dir.join(format!("{tag}_{opt:?}_{}_{serial}.ll", process::id()));
    let name = workspace_root().join("tests/arena_matrix.axle");
    let opts = PipelineOptions {
        opt_level: opt,
        ..Default::default()
    };
    compile_emit_with_opts(
        source,
        &name.to_string_lossy(),
        &out.to_string_lossy(),
        EmitKind::LlvmRaw,
        opts,
    )
    .unwrap_or_else(|()| panic!("{tag}: the program must compile at {opt:?}"));
    let ir = fs::read_to_string(&out).unwrap_or_else(|e| panic!("{tag}: read the IR: {e}"));
    let _ = fs::remove_file(&out);
    ir
}

/// Build and run `source` at `O0` and `O2`, and require the exit code `0` at
/// both. The program checks its own values, so a non-zero code is a wrong one.
pub(super) fn assert_runs(tag: &str, source: &str) {
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(source, AllocCounter::Uncounted, tag, level);
        assert_eq!(
            code,
            Some(0),
            "{tag}: a value the program checks is wrong at {level:?}\n{stderr}"
        );
    }
}

/// [`assert_runs`] with the allocation tally held to `allocs == frees` at `O0`,
/// where the tally is the release plan: a buffer released twice or never is a
/// gap the exit code does not show.
pub(super) fn assert_balanced_run(tag: &str, source: &str) {
    let (allocs, frees) = tally_at(source, tag, OptLevel::O0);
    assert_eq!(
        allocs, frees,
        "{tag}: {allocs} allocations, {frees} releases at O0"
    );
    let (code, stderr) =
        build_source_and_run_at(source, AllocCounter::Uncounted, tag, OptLevel::O2);
    assert_eq!(
        code,
        Some(0),
        "{tag}: a value the program checks is wrong at O2\n{stderr}"
    );
}

/// `true` when `body` calls `callee`; the `declare` of it elsewhere in the module
/// is not a site.
pub(super) fn calls(body: &str, callee: &str) -> bool {
    body.lines()
        .any(|line| line.contains("call ") && line.contains(&call_needle(callee)))
}

/// `true` when `body` takes fresh storage from the allocator.
pub(super) fn allocates(body: &str) -> bool {
    ALLOCATING_CALLS.iter().any(|callee| calls(body, callee))
}

/// `true` when `body` gives storage back to the allocator.
pub(super) fn releases(body: &str) -> bool {
    RELEASING_CALLS.iter().any(|callee| calls(body, callee))
}

/// `true` when `body` computes any `arena.*` value, which is how a bump names
/// what it hands out.
pub(super) fn bumps_the_arena(body: &str) -> bool {
    body.lines()
        .any(|line| line.trim_start().starts_with("%arena."))
}

/// How many arena marks `body` packs: one per scope that rewinds.
pub(super) fn arena_marks(body: &str) -> usize {
    let mark = format!("%{}", labels::LL_ARENA_MARK_PACK);
    body.lines()
        .filter(|line| {
            let line = line.trim_start();
            line.starts_with(&mark) && line.contains(" = ")
        })
        .count()
}

/// Require that `function` bumps the arena and its rewind reclaims the bump: it
/// takes a mark, rewinds to it, and reaches the allocator for nothing.
pub(super) fn assert_arena_array(tag: &str, source: &str, function: &str) {
    let ir = raw_ir_of(source, tag, OptLevel::O3);
    let body = function_body(&ir, function);
    assert!(
        bumps_the_arena(body),
        "{tag}: `{function}` holds a frame-bounded buffer, which is an arena bump:\n{body}"
    );
    assert!(
        !allocates(body) && !releases(body),
        "{tag}: `{function}` reaches the allocator for a buffer its rewind reclaims:\n{body}"
    );
    assert_rewinds(tag, function, body);
}

/// [`assert_arena_array`] for a function that raises or catches an exception,
/// whose own object is an allocator call and its handler a release, so neither
/// can be held to "no allocator": the bump and the mark stay.
pub(super) fn assert_arena_array_beside_an_exception(tag: &str, source: &str, function: &str) {
    let ir = raw_ir_of(source, tag, OptLevel::O3);
    let body = function_body(&ir, function);
    assert!(
        bumps_the_arena(body),
        "{tag}: `{function}` holds a frame-bounded buffer, which is an arena bump:\n{body}"
    );
    assert_rewinds(tag, function, body);
}

/// A bump is reclaimed by a mark taken at entry and a rewind that compares the
/// counts before the bare store.
fn assert_rewinds(tag: &str, function: &str, body: &str) {
    assert!(
        arena_marks(body) >= 1 && body.contains(labels::LL_ARENA_RESET_UNCHANGED),
        "{tag}: `{function}` bumps the arena, so it takes a mark and rewinds to it:\n{body}"
    );
}

/// Require that `function` takes its buffer from the allocator and places none
/// in the arena: the buffer outlives, or is released apart from, the frame.
pub(super) fn assert_heap_array(tag: &str, source: &str, function: &str) {
    let ir = raw_ir_of(source, tag, OptLevel::O3);
    let body = function_body(&ir, function);
    assert!(
        allocates(body),
        "{tag}: `{function}` hands its buffer to a name that outlives the frame, so it \
         stays on the allocator:\n{body}"
    );
    assert!(
        !bumps_the_arena(body),
        "{tag}: `{function}` must not place that buffer in the arena:\n{body}"
    );
}

/// The check every scenario ends with. A wrong value is added to the log as
/// [`VALUE_MISMATCH`], so the exit code is non-zero without a second channel.
fn guarded(scenario: &str) -> String {
    format!(
        "fn expect_eq(mut log : Shared<Log>, got : i32, want : i32) : void {{
    if (got != want) {{ log.n = log.n + {VALUE_MISMATCH}; }}
}}
{scenario}"
    )
}

/// The whole program a scenario runs in: the prelude, the scenario, and a `main`
/// exiting `log.n - expected`.
fn scenario_source(expected: i32, scenario: &str) -> String {
    let log = scenario_argument(scenario);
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

/// How `main` hands the log to `scenario`: the call site grants the right the
/// scenario's parameter claims, so a scenario that writes the log is lent it
/// `mut` and every other one reads it.
pub(super) fn scenario_argument(scenario: &str) -> &'static str {
    match scenario.contains("fn scenario(mut log") {
        true => "mut log",
        false => "log",
    }
}

/// [`assert_drop_count`] for a scenario that may call `expect_eq`.
pub(super) fn assert_guarded_drop_count(tag: &str, expected: i32, scenario: &str) {
    assert_drop_count(tag, expected, &guarded(scenario));
}

/// A scenario whose objects live in the arena of `holder`: that function must
/// register a finalizer per object and drain them before it rewinds, and the
/// log must read `expected` — which, written as a digit sequence, fixes the
/// order the drain ran in.
pub(super) fn assert_arena_finalizers(tag: &str, expected: i32, holder: &str, scenario: &str) {
    let scenario = guarded(scenario);
    let ir = raw_ir_of(&scenario_source(expected, &scenario), tag, OptLevel::O0);
    let body = function_body(&ir, holder);
    for entry in [
        symbol::ARENA_PUSH_FINALIZER,
        symbol::ARENA_RUN_FINALIZERS_TO,
    ] {
        assert!(
            calls(body, entry),
            "{tag}: premise: `{holder}` keeps its objects in the arena, so it must call \
             `{entry}`:\n{body}"
        );
    }
    assert_drop_count(tag, expected, &scenario);
}

/// A scenario whose objects take neither the allocator nor its release: the
/// stack or the arena holds them, and the log must read `expected`.
pub(super) fn assert_drop_count_off_the_heap(tag: &str, expected: i32, scenario: &str) {
    let scenario = guarded(scenario);
    let ir = raw_ir_of(&scenario_source(expected, &scenario), tag, OptLevel::O0);
    let body = function_body(&ir, "scenario");
    assert!(
        !allocates(body) && !releases(body),
        "{tag}: premise: `scenario` must not reach the allocator for these objects:\n{body}"
    );
    assert_drop_count(tag, expected, &scenario);
}

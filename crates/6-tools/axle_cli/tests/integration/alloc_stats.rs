//! `--alloc-stats` end-to-end: the produced program counts its own allocations.
//!
//! Every memory decision this compiler makes is visible statically — a tier
//! stamped on the HIR, an allocator symbol resolved from a table. None of it
//! says how many times a site *ran*, and the difference between a site that
//! allocates once and one that allocates three times per iteration is the whole
//! subject. These two tests are the guard on the only thing that answers it.
//!
//! Both halves matter. The first asserts a build with the flag reports what the
//! program did; the second asserts a build without it says nothing at all,
//! which is what makes the instrumentation free rather than merely cheap. A
//! counter that reported unconditionally would pass the first test while making
//! every ordinary program pay for it.
//!
//! The counter is also the only guard a **leak** has. A missing release changes
//! no answer and crashes nothing, so the sample corpus — which asserts exit
//! codes — passes over it without a word. The `own`-parameter tests at the
//! bottom are here for that reason and no other.
//!
//! **The level is part of the reading.** At `O2` the tally reports what the
//! optimiser left of the program's allocations: LLVM reuses the block a `free`
//! returns for the next `malloc` of the same size, and drops an allocation
//! whose bytes are never read, so a site the compiler emitted can be absent
//! from the count. At `O0` nothing but the compiler has acted, and the tally is
//! the **release plan** it emitted. A test of what a user's build does reads
//! the tally at `O2`; a test of the plan itself reads it at `O0`.

use std::path::Path;
use std::process::{self, Command};
use std::{env, fs};

use axle_cli::pipeline::{compile_to_binary_with_opts, PipelineOptions};
use axle_common::abi::alloc_report::{self, ALLOCS, FOREIGN_FREES, FREES, LINE_PREFIX};

use axle_codegen::OptLevel;

use super::support::workspace_root;

/// A loop whose body builds a `Pair` holding two `Wrap`s, handed back across a
/// call boundary so nothing can scalarise it away.
///
/// Written as three heap objects per iteration; emitted as **one**.
/// `hir_analyses::field_inline` folds both children into the parent — they are
/// created by its constructor and only ever reached *through* — so the loop
/// makes `ITERATIONS` allocations, not `ITERATIONS * 3`. That is what the
/// counter is here to show: the tier of every site is readable from the HIR,
/// and how many times a site *ran* is not.
///
/// `ITERATIONS` is a floor rather than the total, because the stdlib and
/// runtime bodies folded into the same module allocate too and the redirect
/// counts them by design. The ceiling is what has teeth.
///
/// `make` is kept out of line: spliced into the loop, the parent would be a
/// frame object and the loop would allocate nothing, which is not what this
/// count is here to show.
const ITERATIONS: u64 = 100;

const CHURN: &str = r#"
class Wrap { pub(file) value : i64; Wrap(v : i64) { self.value = v; } }
class Pair {
    pub(file) a : Wrap;
    pub(file) b : Wrap;
    Pair(v1 : i64, v2 : i64) { self.a = new Wrap(v1); self.b = new Wrap(v2); }
}

@inline(never)
fn make(v : i64) : Pair { return new Pair(v, v + 1); }

fn main() : i32 {
    var acc : i64 = 0;
    for (i of 0..100) {
        var p : Pair = make(i);
        acc = acc + p.a.value;
    }
    if (acc != 4950) { return 1; }
    return 0;
}
"#;

/// Whether a build links the allocation counter (`--alloc-stats`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AllocCounter {
    /// The counter is linked and prints its tally at exit.
    Counted,
    /// An ordinary build.
    Uncounted,
}

/// Build `CHURN` with the given counter and return `(exit code, stderr)`.
fn build_and_run(alloc_stats: AllocCounter, tag: &str) -> (Option<i32>, String) {
    build_source_and_run(CHURN, alloc_stats, tag)
}

/// Build `source` with the given flag and return `(exit code, stderr)`.
///
/// `pub(super)` so the marked-corpus sweep in [`super::alloc_balanced`] builds
/// through the same path — a second builder would be a second answer to what
/// a stats build is. It builds at `O2`, the level a user's release build uses;
/// [`build_source_and_run_at`] names the level for a caller reading the
/// compiler's release plan instead.
pub(super) fn build_source_and_run(
    source: &str,
    alloc_stats: AllocCounter,
    tag: &str,
) -> (Option<i32>, String) {
    build_source_and_run_at(source, alloc_stats, tag, OptLevel::O2)
}

/// [`build_source_and_run`] at an explicit optimisation level.
///
/// The level decides what the tally means. At `O2` the optimiser has also
/// acted — it reuses a freed block for the next `malloc` of the same size and
/// drops an allocation nothing reads — so the count measures the optimiser as
/// much as the compiler. At `O0` nothing but the compiler has acted, and the
/// count is the release plan sema and codegen emitted.
pub(super) fn build_source_and_run_at(
    source: &str,
    alloc_stats: AllocCounter,
    tag: &str,
    opt_level: OptLevel,
) -> (Option<i32>, String) {
    let src_name = workspace_root().join("tests/alloc_stats_churn.axle");
    let build = StatsBuild {
        source,
        source_name: &src_name.to_string_lossy(),
        alloc_stats,
        tag,
        opt_level,
    };
    build
        .run()
        .unwrap_or_else(|| panic!("compile failed with {alloc_stats:?}"))
}

/// Build the sample at `path` with the allocation counter, at the level a
/// user's release build uses, and return `(exit code, stderr)` — `None` when
/// it does not build.
///
/// The sample is named to the compiler by its own path, so a module it imports
/// from beside itself resolves as it does in the corpus run.
pub(super) fn build_sample_and_run(
    path: &Path,
    source: &str,
    tag: &str,
) -> Option<(Option<i32>, String)> {
    let build = StatsBuild {
        source,
        source_name: &path.to_string_lossy(),
        alloc_stats: AllocCounter::Counted,
        tag,
        opt_level: OptLevel::O2,
    };
    build.run()
}

/// One build of a source to a throwaway executable, and its run.
struct StatsBuild<'a> {
    source: &'a str,
    /// The path the compiler is told the source lives at.
    source_name: &'a str,
    alloc_stats: AllocCounter,
    /// What tells this build's executable from a concurrent one's.
    tag: &'a str,
    opt_level: OptLevel,
}

impl StatsBuild<'_> {
    /// Compile, run, remove the executable; `None` when the compile fails.
    fn run(&self) -> Option<(Option<i32>, String)> {
        let out_dir = env::temp_dir().join("axle_alloc_stats");
        let _ = fs::create_dir_all(&out_dir);
        let nonce = crate::scratch::unique_nonce();
        let exe = out_dir.join(if cfg!(windows) {
            format!("churn_{}_{}_{nonce}.exe", self.tag, process::id())
        } else {
            format!("churn_{}_{}_{nonce}", self.tag, process::id())
        });
        let opts = PipelineOptions {
            opt_level: self.opt_level,
            alloc_stats: self.alloc_stats == AllocCounter::Counted,
            ..Default::default()
        };
        compile_to_binary_with_opts(self.source, self.source_name, &exe.to_string_lossy(), opts)
            .ok()?;
        let out = Command::new(&exe)
            .output()
            .unwrap_or_else(|e| panic!("spawn {}: {e}", exe.display()));
        let _ = fs::remove_file(&exe);
        Some((
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }
}

/// `true` for the report's tally line: the prefix, then the first key.
pub(super) fn is_tally_line(line: &str) -> bool {
    line.strip_prefix(LINE_PREFIX)
        .and_then(|rest| rest.strip_prefix(ALLOCS))
        .is_some_and(|rest| rest.starts_with('='))
}

/// How many blocks `stderr` says were freed that the allocator never handed out. The
/// report has a line for them only when there are some.
pub(super) fn foreign_frees_of(stderr: &str) -> u64 {
    let opening = format!("{LINE_PREFIX}{FOREIGN_FREES}=");
    stderr
        .lines()
        .find(|line| line.starts_with(&opening))
        .map_or(0, |line| field(line, FOREIGN_FREES))
}

/// Read `key=<u64>` out of the report line.
pub(super) fn field(report: &str, key: &str) -> u64 {
    report
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix(&format!("{key}="))?.parse::<u64>().ok())
        .unwrap_or_else(|| panic!("no `{key}=` in report:\n{report}"))
}

/// Blocks the report counts as released for each exception a program raises.
///
/// A raised exception is a module `malloc`, counted on the way out, and the
/// runtime's own release of it joins the redirect table, so it is counted on
/// the way back: a program that raises and catches reads one more release than
/// the buffers it freed itself.
pub(super) const EXCEPTION_RELEASES_PER_RAISE: u64 = 1;

/// The releases in `report` that are not the exception objects of `raised`
/// raises: the blocks the program itself handed back.
///
/// A report with fewer releases than its raises owe is a counter that stopped
/// seeing the exception's release, which is a finding about the counter and
/// not a leak in the program, so it names itself instead of reading as zero
/// buffers.
pub(super) fn releases_excluding_exceptions(report: &str, raised: u64) -> u64 {
    let exception_releases = raised * EXCEPTION_RELEASES_PER_RAISE;
    field(report, FREES)
        .checked_sub(exception_releases)
        .unwrap_or_else(|| {
            panic!(
                "{raised} raised exception(s) owe {exception_releases} release(s) \
                 and the report counts fewer:\n{report}"
            )
        })
}

/// The instrumented build reports a tally that matches what the program did:
/// one object per iteration — not the three it declares — and every one freed.
#[test]
fn test_alloc_stats_build_reports_the_programs_allocations() {
    let (code, stderr) = build_and_run(AllocCounter::Counted, "on");
    assert_eq!(code, Some(0), "the program itself must still be correct");
    let report = stderr
        .lines()
        .find(|line| is_tally_line(line))
        .unwrap_or_else(|| panic!("no tally on stderr:\n{stderr}"));

    let allocs = field(report, ALLOCS);
    assert!(
        allocs >= ITERATIONS,
        "the parent is still one allocation per iteration, got {allocs}: {report}"
    );
    // The assertion with teeth. Declared, this loop is three objects an
    // iteration; emitted, the two children live inside the parent and only the
    // parent is allocated. A regression in `field_inline` — or in the codegen
    // that reads it — puts the other two back, and nothing else in the corpus
    // would notice, because the program's *answer* is unchanged either way.
    assert!(
        allocs < ITERATIONS * 3,
        "both children are folded into the parent, so the loop must allocate \
         well under three per iteration, got {allocs}: {report}"
    );
    // Nothing here leaks, so the two counters meet. A gap would be the finding,
    // which is exactly why `free` is redirected alongside the allocators.
    assert_eq!(
        field(report, FREES),
        allocs,
        "every allocation is freed in this program: {report}"
    );
    assert!(field(report, alloc_report::BYTES) >= allocs, "{report}");
    assert!(
        stderr.contains(&format!("{LINE_PREFIX}{} ", alloc_report::HISTOGRAM)),
        "the size histogram is half the answer:\n{stderr}"
    );
}

/// A measured build answers even when nothing it can count ran. A program
/// that makes no allocator call the redirect reaches — here none at all — is
/// the shape of every program whose memory lives inside the staticlib (a
/// `Shared<T>` block, a task's argument block), and silence there read as a
/// flag that was never wired.
///
/// `allocs=0` is asserted rather than tolerated: it is what makes this the
/// zero path, and a tally above zero would let the test pass without it.
#[test]
fn test_alloc_stats_build_reports_a_zero_tally_rather_than_nothing() {
    const NOTHING_TO_COUNT: &str = r#"
fn main() : i32 {
    return 0;
}
"#;
    let (code, stderr) =
        build_source_and_run(NOTHING_TO_COUNT, AllocCounter::Counted, "nothing_to_count");
    assert_eq!(code, Some(0), "the program itself must still be correct");
    let report = stderr
        .lines()
        .find(|line| is_tally_line(line))
        .unwrap_or_else(|| panic!("a measured build must always report; stderr:\n{stderr}"));
    assert_eq!(field(report, ALLOCS), 0, "{report}");
    assert_eq!(
        field(report, alloc_report::MEAN_BYTES),
        0,
        "a zero run reports a zero mean, not a division by zero: {report}"
    );
    assert!(
        stderr.contains(&format!("{LINE_PREFIX}{}", alloc_report::HISTOGRAM)),
        "the histogram line is printed, empty:\n{stderr}"
    );
}

/// The half that keeps the instrumentation free: the same program, built
/// without the flag, says nothing. The counters are linked into every binary —
/// what must not happen is their being *reached*.
#[test]
fn test_plain_build_reports_nothing() {
    let (code, stderr) = build_and_run(AllocCounter::Uncounted, "off");
    assert_eq!(code, Some(0));
    assert!(
        !stderr.contains(LINE_PREFIX),
        "an ordinary build must not pay for, or print, the tally:\n{stderr}"
    );
}

/// The tally of a program built with the flag, or a panic naming what it said.
///
/// `pub(super)` so the reassignment matrix in [`super::realias_matrix`] counts
/// through the same reading — a second tally helper would be a second answer
/// to "what did this program allocate". It counts at `O2`; [`tally_at`] names
/// the level for a caller reading the compiler's release plan instead.
pub(super) fn tally(source: &str, tag: &str) -> (u64, u64) {
    tally_at(source, tag, OptLevel::O2)
}

/// [`tally`] at an explicit optimisation level.
///
/// At `O0` the count is the release plan sema and codegen emitted; at `O2` the
/// optimiser has also acted on it, and the count is what it left — see the
/// module header.
pub(super) fn tally_at(source: &str, tag: &str, opt_level: OptLevel) -> (u64, u64) {
    let (code, stderr) = build_source_and_run_at(source, AllocCounter::Counted, tag, opt_level);
    assert_eq!(code, Some(0), "{tag}: the program itself must be correct");
    let report = stderr
        .lines()
        .find(|line| is_tally_line(line))
        .unwrap_or_else(|| {
            panic!(
                "{tag}: no tally on stderr:
{stderr}"
            )
        });
    (field(report, ALLOCS), field(report, FREES))
}

/// `own` transfers, so the callee owes the release — and owes it whether or not
/// it ever writes the parameter down.
///
/// The caller drops its own release at an `own` argument; the callee only ever
/// owed one through a *local*, so a parameter the body never binds was released
/// by nobody. Both shapes the ledger releases are here, because both measured
/// `frees=0`: a `T[]` buffer and an owned object.
///
/// Nothing about this shows up in an exit code, which is why it is asserted on
/// the counter.
#[test]
fn test_alloc_stats_own_parameter_is_released_by_the_callee() {
    const OWN_ARRAY: &str = r#"
pub fn take(own xs : i64[]) : i64 { return xs[0]; }

fn main() : i32 {
    var k : i64 = 0;
    while (k < 20) {
        var a = new i64[4];
        a[0] = k;
        if (take(own a) != k) { return 1; }
        k = k + 1;
    }
    return 0;
}
"#;
    const OWN_OBJECT: &str = r#"
class Box { pub(file) v : i64; Box(v : i64) { self.v = v; } }

fn make(v : i64) : Box { return new Box(v); }
pub fn take(own b : Box) : i64 { return b.v; }

fn main() : i32 {
    var k : i64 = 0;
    while (k < 20) {
        var b = make(k);
        if (take(own b) != k) { return 1; }
        k = k + 1;
    }
    return 0;
}
"#;
    // The same two shapes with the parameter given a name, and with two names.
    // The array declaration path claims unconditionally; the object one claims
    // on a *provenance* a bare parameter is none of. Same fact, two answers,
    // because the fact is read off the initialiser's shape.
    const REBOUND_ARRAY: &str = r#"
pub fn take(own xs : i64[]) : i64 { var b = xs; var c = b; return c[0]; }

fn main() : i32 {
    var k : i64 = 0;
    while (k < 20) {
        var a = new i64[4];
        a[0] = k;
        if (take(own a) != k) { return 1; }
        k = k + 1;
    }
    return 0;
}
"#;
    const REBOUND_OBJECT: &str = r#"
class Box { pub(file) v : i64; Box(v : i64) { self.v = v; } }

fn make(v : i64) : Box { return new Box(v); }
pub fn take(own b : Box) : i64 { var c = b; let d = c; return d.v; }

fn main() : i32 {
    var k : i64 = 0;
    while (k < 20) {
        var b = make(k);
        if (take(own b) != k) { return 1; }
        k = k + 1;
    }
    return 0;
}
"#;
    for (tag, src) in [
        ("own_array", OWN_ARRAY),
        ("own_object", OWN_OBJECT),
        ("rebound_array", REBOUND_ARRAY),
        ("rebound_object", REBOUND_OBJECT),
    ] {
        let (allocs, frees) = tally(src, tag);
        assert!(allocs >= 20, "{tag}: the loop allocates, got {allocs}");
        assert_eq!(frees, allocs, "{tag}: every allocation is released");
    }
}

/// A block the module allocated and the runtime releases is counted at both
/// ends.
///
/// The runtime frees a coroutine frame's owned slot and a join's buffer from
/// inside the staticlib, where the redirect of the module's `free` does not
/// reach; unless that release is reported, each of these programs reads as
/// `frees=0` while the objects are in fact released.
#[test]
fn test_alloc_stats_runtime_release_of_a_module_block_is_counted() {
    const WAITING_OWN_OBJECT: &str = r#"
class Node { pub(file) v : i32; Node(v : i32) { self.v = v; } }

fn work(own n : Node) : i32 {
    sleep(1);
    return n.v;
}

fn main() : i32 {
    let r : i32 = await spawn work(new Node(7));
    if (r != 7) { return 1; }
    return 0;
}
"#;
    const FUTURE_ALL_OBJECTS: &str = r#"
class Node { pub(file) v : i32; Node(v : i32) { self.v = v; } }

fn make(v : i32) : Node {
    sleep(1);
    return new Node(v);
}

fn main() : i32 {
    let nodes : Node[] = await Future::all([ spawn make(1), spawn make(2), spawn make(3) ]);
    if (nodes[0].v + nodes[1].v + nodes[2].v != 6) { return 1; }
    return 0;
}
"#;
    for (tag, src) in [
        ("waiting_own_object", WAITING_OWN_OBJECT),
        ("future_all_objects", FUTURE_ALL_OBJECTS),
    ] {
        let (allocs, frees) = tally_at(src, tag, OptLevel::O0);
        assert!(allocs >= 1, "{tag}: the program allocates, got {allocs}");
        assert_eq!(frees, allocs, "{tag}: every allocation is released");
    }
}

/// The other direction: a body that hands the parameter on must **not** release
/// it too.
///
/// Four give-aways, each one the position a different producer recognises: a
/// hand-written `free`, a return, a forward to another `own` callee, and a store
/// into a container. Each must balance — a second release would show as
/// `frees > allocs`, and, on a real allocator, as a crash.
///
/// Each is written with the re-bind in front of it, because a re-bind wrongly
/// claims the release the hand-off has already given away (`let c = xs;
/// drop xs;` exits 127). The hand-off is filed against the parameter's
/// backing, so the re-bind collapses onto it and gets that answer instead.
#[test]
fn test_alloc_stats_own_parameter_handed_on_is_released_once() {
    const GIVEN_AWAY: &str = r#"
class Holder { pub(file) buf : i64[]; Holder(buf : i64[]) { self.buf = buf; } }

fn sink(own xs : i64[]) : i64 { var b = xs; return b[0]; }
fn by_hand(own xs : i64[]) : i64 { var c = xs; let v = c[0]; drop xs; return v; }
fn handed_back(own xs : i64[]) : i64[] { var c = xs; if (c[0] < 0) { return c; } return xs; }
fn forwarded(own xs : i64[]) : i64 { var c = xs; let v = c[0]; return sink(own xs) + v - v; }
fn parked(own xs : i64[]) : i64 { var c = xs; let v = c[0]; let h = new Holder(xs); return h.buf[0] + v - v; }

fn fresh(v : i64) : i64[] { var a = new i64[4]; a[0] = v; return a; }

fn main() : i32 {
    var k : i64 = 0;
    while (k < 20) {
        if (by_hand(fresh(k)) != k) { return 1; }
        let back = handed_back(fresh(k));
        if (back[0] != k) { return 2; }
        if (forwarded(fresh(k)) != k) { return 3; }
        if (parked(fresh(k)) != k) { return 4; }
        k = k + 1;
    }
    return 0;
}
"#;
    let (allocs, frees) = tally(GIVEN_AWAY, "given_away");
    assert!(allocs >= 80, "four buffers per iteration, got {allocs}");
    assert_eq!(
        frees, allocs,
        "each buffer is released exactly once, by whoever it was handed to"
    );
}

/// **An `own` parameter handed back is released by the caller that binds it.**
///
/// The third provenance of sole ownership, and the one that was not being read:
/// `own` transferred the object in, the callee hands it straight back, and the
/// caller binding the result is again its only owner. Reading only "was it
/// allocated here" left the object leaking on both sides at once — the caller
/// saw a call it could not prove fresh, the callee saw a parameter it had given
/// away.
///
/// The `chained` half is the refusal that must survive: `return self` is builder
/// chaining, the receiver belongs to the caller, and a release at the binding of
/// the result would be its second. It balances either way, so what it guards is
/// the direction the counter cannot show — which is why the sample corpus runs
/// it too.
#[test]
fn test_alloc_stats_object_handed_back_from_an_own_param_is_released() {
    const HANDED_BACK: &str = r#"
class Node { pub(file) v : i64; Node(v : i64) { self.v = v; } drop() { } }

fn make(v : i64) : Node { return new Node(v); }
fn hand_back(own n : Node) : Node { return n; }
fn hand_back_rebound(own n : Node) : Node { var c = n; if (c.v < 0) { return c; } return n; }
fn chained(own n : Node) : i64 { var c = n; return c.v; }

fn main() : i32 {
    var k : i64 = 0;
    while (k < 20) {
        var a = hand_back(make(k));
        if (a.v != k) { return 1; }
        var b = hand_back_rebound(make(k));
        if (b.v != k) { return 2; }
        if (chained(make(k)) != k) { return 3; }
        k = k + 1;
    }
    return 0;
}
"#;
    let (allocs, frees) = tally(HANDED_BACK, "handed_back");
    assert!(allocs >= 60, "three objects per iteration, got {allocs}");
    assert_eq!(
        frees, allocs,
        "each object is released exactly once, by whoever ended up holding it"
    );
}

/// **A field store that supersedes one the same constructor made releases the
/// value it displaces.**
///
/// A class field's `= expr` initialiser is prepended to every constructor body,
/// so a defaulted field the constructor also assigns is two stores into one
/// slot. The first value has no other reference: unreclaimed it leaks once per
/// construction, and a constructor is the one place the general field-store
/// rule does not apply — before a field's first store the slot holds whatever
/// `zero_init` left, which is nothing to free.
///
/// `Defaulted` is that shape and `ByHand` is the same two stores written out,
/// because they must not be able to answer differently: the initialiser is
/// sugar for the assignment, and a reclaim that read the sugar rather than the
/// store would cover one and miss the other.
///
/// `Once` is the control, and it carries the whole weight of the assertion
/// being about *this* rule: it balances only if the reclaim stays off a first
/// store. A blanket release in constructors would free a slot holding
/// zero-init null there — harmless — but the same blanket over a real value is
/// the double-free this pass exists to make impossible, so a green result here
/// with `Once` absent would prove nothing.
///
/// Both leaking shapes measured `frees` at half `allocs` before the reclaim
/// reached a constructor's superseded stores, and neither changes an exit code
/// — which is why this is asserted on the counter and cannot be a sample.
#[test]
fn test_alloc_stats_superseded_constructor_store_is_released() {
    const SUPERSEDED: &str = r#"
class Defaulted {
    pub(file) buf : i64[] = new i64[4];
    Defaulted() { self.buf = new i64[8]; }
}

class ByHand {
    pub(file) buf : i64[];
    ByHand() {
        self.buf = new i64[4];
        self.buf = new i64[8];
    }
}

class Once {
    pub(file) buf : i64[];
    Once() { self.buf = new i64[8]; }
}

fn main() : i32 {
    var k : i64 = 0;
    while (k < 20) {
        var a = new Defaulted();
        a.buf[0] = k;
        if (a.buf[0] != k) { return 1; }
        var b = new ByHand();
        b.buf[0] = k;
        if (b.buf[0] != k) { return 2; }
        var c = new Once();
        c.buf[0] = k;
        if (c.buf[0] != k) { return 3; }
        k = k + 1;
    }
    return 0;
}
"#;
    let (allocs, frees) = tally(SUPERSEDED, "superseded_ctor_store");
    // Five buffers per iteration — two each for the shapes that store twice,
    // one for the control — plus the three objects holding them.
    assert!(allocs >= 100, "five buffers per iteration, got {allocs}");
    assert_eq!(
        frees, allocs,
        "the displaced buffer is released by the store that displaces it"
    );
}

/// **An owned value passed straight into a call is released.**
///
/// Every provenance of sole ownership the drop pass recognises is recognised in
/// *initialiser* position, against a `VariableDecl`'s local. A value that never
/// becomes a local was therefore never released: `sum(make(), 3)` measured
/// `frees=0` against `allocs=50`, where the same value bound first measured
/// 50/50. `own_arg_temps` gives it the name, and the machinery that already
/// works on names decides — including the decision *not* to release.
///
/// That last part is what `given_away` is here for, and it is the direction
/// that would corrupt rather than leak: the callee takes the object with `own`,
/// so the temp is moved out of and must get **no** release. Balanced either
/// way, so what it guards is what the counter cannot show — which is why the
/// program also checks its own values and the sample corpus runs the shape.
///
/// `bound` is the control on the other side: it must stay correct, so a change
/// that doubled its releases would show here rather than in a tally
/// that only ever went up.
#[test]
fn test_alloc_stats_owned_argument_temporary_is_released() {
    const TEMPORARIES: &str = r#"
class Box { pub(file) v : i64; Box(v : i64) { self.v = v; } }

fn mk(v : i64) : Box { return new Box(v); }
fn borrowed(b : Box) : i64 { return b.v; }
fn given_away(own b : Box) : i64 { return b.v; }

fn fresh(v : i64) : i64[] { var a = new i64[4]; a[0] = v; return a; }
fn first(xs : i64[]) : i64 { return xs[0]; }

fn main() : i32 {
    var k : i64 = 0;
    while (k < 20) {
        var a : i64 = first(fresh(k));      // buffer, never bound
        if (a != k) { return 1; }
        var b : i64 = borrowed(mk(k));      // object, never bound, caller keeps
        if (b != k) { return 2; }
        var c : i64 = given_away(mk(k));    // object, never bound, callee takes
        if (c != k) { return 3; }
        let held : i64[] = fresh(k);        // the control: bound first
        let d : i64 = first(held);
        if (d != k) { return 4; }
        k = k + 1;
    }
    return 0;
}
"#;
    let (allocs, frees) = tally(TEMPORARIES, "owned_arg_temporary");
    // Four allocations an iteration: two buffers, two objects.
    assert!(allocs >= 80, "four per iteration, got {allocs}");
    assert_eq!(
        frees, allocs,
        "a temporary is released by whoever ended up holding it, exactly once"
    );
}

/// **A getter's result is not an acquisition.** A method that hands back a
/// buffer its object still owns (`return self.px`) yields a value nothing in
/// the caller names, so it reaches a backing nothing else names — and a ledger
/// that granted the first claim on any unclaimed backing would grant that one:
/// the object's own buffer, freed by its caller once per call and once more by
/// the destructor. A release is filed only against a stated acquisition, and a
/// call nothing proves fresh states none.
///
/// Three shapes, because each reached the door a different way: the argument
/// form is what `own_arg_temps` names, the bound form is the hand-written
/// declaration, and the object form is the control that was already refused
/// by the fresh-return proof and must stay refused.
#[test]
fn test_alloc_stats_getter_result_is_not_released_by_the_caller() {
    const GETTERS: &str = r#"
class Frame {
    px : i32[] = new i32[8];
    pub fn pixels(self) : i32[] { return self.px; }
    pub fn viaLocal(self) : i32[] { var p : i32[] = self.px; return p; }
}

class Leaf { pub(file) n : i32 = 0; }
class Holder {
    leaf : Leaf = new Leaf();
    pub fn inner(self) : Leaf { return self.leaf; }
}

fn fill(mut buf : i32[], v : i32) : void { buf[0] = v; }
fn bump(mut l : Leaf) : void { l.n = l.n + 1; }

fn main() : i32 {
    let f = new Frame();
    let h = new Holder();
    var k : i32 = 0;
    while (k < 50) {
        fill(f.pixels(), k);                 // argument form
        var p : i32[] = f.pixels();          // bound form
        p[1] = k;
        fill(f.viaLocal(), k);               // a field parked in a local first
        bump(h.inner());                     // the object control
        k = k + 1;
    }
    if (f.pixels()[0] != 49 || f.pixels()[1] != 49) { return 1; }
    if (h.inner().n != 50) { return 2; }
    return 0;
}
"#;
    let (allocs, frees) = tally(GETTERS, "getter_result");
    assert!(
        allocs >= 1,
        "the frame's buffer is a real allocation, got {allocs}"
    );
    assert_eq!(
        frees, allocs,
        "a buffer handed back by its owner's method is released by that owner alone"
    );
}

/// **A hand-back chain is proven link by link.** `wrap` returns `fresh()`'s
/// result, and `fresh` returns a buffer it allocated: the fresh-return verdict
/// is a fixpoint over the call graph, so the caller of `wrap` owns what it
/// binds and releases it. Before the fixpoint a call on a return path was
/// unproven and the chain leaked one buffer per level.
#[test]
fn test_alloc_stats_a_returned_call_result_is_proven_through_the_chain() {
    const CHAIN: &str = r#"
fn fresh(v : i64) : i64[] { var a = new i64[4]; a[0] = v; return a; }
fn wrap(v : i64) : i64[] { return fresh(v); }
fn twice(v : i64) : i64[] { let w = wrap(v); return w; }

fn main() : i32 {
    var k : i64 = 0;
    while (k < 20) {
        var a = wrap(k);
        if (a[0] != k) { return 1; }
        var b = twice(k);
        if (b[0] != k) { return 2; }
        k = k + 1;
    }
    return 0;
}
"#;
    let (allocs, frees) = tally(CHAIN, "returned_call_chain");
    assert!(allocs >= 40, "two buffers per iteration, got {allocs}");
    assert_eq!(
        frees, allocs,
        "each level hands the buffer on, and the last owner releases it"
    );
}

/// The program the constructor-argument tests share: `Tree` only reads its
/// buffer argument, and `make` hands the new object out.
const READ_ONLY_CONSTRUCTOR_ARGUMENT: &str = r#"
class Tree {
    pub lo : i64[];
    Tree(bounds : i64[], count : i32) {
        self.lo = new i64[count as i64];
        for (i of 0..count) { self.lo[i] = bounds[i]; }
    }
}
fn make(n : i32) : Tree {
    var bounds : i64[] = new i64[n as i64];
    return new Tree(bounds, n);
}
fn main() : i32 {
    var keep : i32 = 0;
    for (t of 0..10) { let tr : Tree = make(64); keep = keep + tr.lo.length as i32; }
    return keep - 640;
}
"#;

/// **A constructor that only reads its argument does not keep it alive.**
/// `return new Tree(bounds, n)` holds every argument local out of the exit's
/// release unless the constructor's own retention says it lets the argument go.
#[test]
fn test_alloc_stats_returned_object_releases_a_read_only_constructor_argument() {
    let (allocs, frees) = tally_at(
        READ_ONLY_CONSTRUCTOR_ARGUMENT,
        "ctor_read_only_arg_returned",
        OptLevel::O0,
    );
    assert!(allocs >= 30, "three per iteration, got {allocs}");
    assert_eq!(
        frees, allocs,
        "the buffer the constructor only read is released at the exit"
    );
}

/// The same object bound to a local and then returned takes the same door.
#[test]
fn test_alloc_stats_bound_object_releases_a_read_only_constructor_argument() {
    const RETURNED: &str = "return new Tree(bounds, n);";
    assert_eq!(
        READ_ONLY_CONSTRUCTOR_ARGUMENT.matches(RETURNED).count(),
        1,
        "the bound-object variant rewrites the one returned allocation, or it runs its \
         sibling's program"
    );
    let source = READ_ONLY_CONSTRUCTOR_ARGUMENT.replace(
        RETURNED,
        "let t : Tree = new Tree(bounds, n);\n    return t;",
    );
    let (allocs, frees) = tally_at(&source, "ctor_read_only_arg_bound", OptLevel::O0);
    assert!(allocs >= 30, "three per iteration, got {allocs}");
    assert_eq!(
        frees, allocs,
        "the buffer the constructor only read is released at the exit"
    );
}

/// **A constructor that copies an element out of its argument keeps the array.**
/// `self.first = nodes[0]` points the returned object into storage `nodes`
/// owns, so releasing `nodes` at the exit would free what the object holds. The
/// program must run to a clean exit; whether the array is released is a leak
/// question, never a safety one.
#[test]
fn test_alloc_stats_constructor_storing_an_element_does_not_free_it_under_the_object() {
    const STORES_AN_ELEMENT: &str = r#"
class Node {
    pub v : i64;
    Node(v : i64) { self.v = v; }
}
class Holder {
    pub first : Node;
    Holder(nodes : Node[]) { self.first = nodes[0]; }
}
fn make() : Holder {
    var nodes : Node[] = new Node[2];
    nodes[0] = new Node(5);
    return new Holder(nodes);
}
fn main() : i32 {
    var keep : i64 = 0;
    for (t of 0..10) {
        let h : Holder = make();
        keep = keep + h.first.v;
    }
    return (keep - 50) as i32;
}
"#;
    let (allocs, frees) = tally_at(STORES_AN_ELEMENT, "ctor_stores_element", OptLevel::O0);
    assert!(
        allocs >= 1,
        "the objects are real allocations, got {allocs}"
    );
    assert!(
        frees <= allocs,
        "never a release more than an allocation: {frees} of {allocs}"
    );
}

/// **A call that throws into a `try` of the same frame releases what the `try`
/// body declared.** The body never reaches its own scope exit, so the edge from
/// the call into the dispatch is the only place left to run those releases —
/// and it ran none, leaking one buffer per exception.
///
/// Asserted as a floor rather than `frees == allocs` because the thrown
/// exception object is released through `axle_exception_free`, inside the
/// runtime and past the counter's redirect, so the tally cannot balance. The
/// floor is the buffer half, which is what the edge into the catch owes.
///
/// The alias keeps the buffer on the heap: one only indexed would be bumped in
/// the arena and reclaimed by the iteration's rewind, with no release to place.
#[test]
fn test_alloc_stats_call_throwing_into_a_same_frame_try_releases_the_try_body() {
    const ITERS: u64 = 20;
    const THROWS_INTO_TRY: &str = r#"
fn boom(k : i64) : i64 ! RuntimeException {
    if (k >= 0) { throw RuntimeException("x"); }
    return k;
}

fn main() : i32 {
    var k : i64 = 0;
    var seen : i64 = 0;
    while (k < 20) {
        try {
            var b = new i64[5000];
            b[0] = k;
            let pinned : i64[] = b;
            let r = boom(k);
            b[1] = r;
        } catch e : RuntimeException {
            seen = seen + 1;
        }
        k = k + 1;
    }
    if (seen != 20) { return 1; }
    return 0;
}
"#;
    let (allocs, frees) = tally(THROWS_INTO_TRY, "throws_into_same_frame_try");
    assert!(
        allocs >= ITERS,
        "one buffer per iteration at least, got {allocs}"
    );
    assert!(
        frees >= ITERS,
        "the buffer the `try` body held is released on the edge into the catch, \
         got {frees} releases for {allocs} allocations"
    );
}

/// **A string a container copies is released through the drop the tally sees.**
///
/// `add` and `put` each take a copy of the string they are handed, allocated
/// by the inlined clone through the recycler (counted), and the container
/// releases that copy through `axle_string_free`, which frees from inside the
/// runtime. A tally that saw the clone but not its release read a correct
/// program as leaking every string it stored. Two containers, one string kind
/// each, so the program is balanced by construction and a gap is the counter's.
#[test]
fn test_alloc_stats_strings_copied_into_containers_are_counted_out_and_back() {
    const CONTAINER_COPIES: &str = r#"
use std::collections::ArrayList;
use std::collections::HashMap;
use std::text::i64ToString;

fn main() : i32 {
    let names : ArrayList<string> = new ArrayList<string>();
    let ids : HashMap<string, i32> = new HashMap<string, i32>();
    for (i of 0..40) {
        let listed : string = i64ToString(i as i64);
        names.add(listed);
        let keyed : string = i64ToString((i + 1000) as i64);
        ids.put(keyed, i);
    }
    if (names.size() != 40) { return 1; }
    return 0;
}
"#;
    let (allocs, frees) = tally_at(CONTAINER_COPIES, "string_copies", OptLevel::O0);
    assert!(
        allocs > 0,
        "the containers' copies are counted allocations, got {allocs}"
    );
    assert_eq!(
        frees, allocs,
        "every copy a container made is released through a counted drop"
    );
}

/// **A string the runtime builds is counted at neither end.** A concatenation
/// is allocated inside the staticlib, where no redirect reaches, so its drop is
/// counted only if the tally knows the block was counted out. Counting the
/// release alone would put frees in the tally with no allocation behind them
/// and read a correct program as freeing more than it took.
#[test]
fn test_alloc_stats_runtime_built_strings_do_not_unbalance_the_tally() {
    const INTERPOLATED: &str = r#"
fn main() : i32 {
    for (i of 0..40) {
        let key : string = "k${i}";
        if (key.length < 2) { return 1; }
    }
    return 0;
}
"#;
    let (allocs, frees) = tally_at(INTERPOLATED, "runtime_built_strings", OptLevel::O0);
    assert_eq!(
        frees, allocs,
        "a release is counted only for a block that was counted out"
    );
}

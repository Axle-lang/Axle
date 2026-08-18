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

use super::support::workspace_root;
use axle_cli::pipeline::{compile_to_binary_with_opts, PipelineOptions};
use axle_codegen::OptLevel;
use std::process::Command;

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
const ITERATIONS: u64 = 100;

const CHURN: &str = r#"
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    a : Wrap;
    b : Wrap;
    constructor(v1 : i64, v2 : i64) { self.a = new Wrap(v1); self.b = new Wrap(v2); }
}

fn make(v : i64) : Pair { return new Pair(v, v + 1); }

fn main() : i32 {
    let acc : i64 = 0;
    for (i of 0..100) {
        let p : Pair = make(i);
        acc = acc + p.a.value;
    }
    if (acc != 4950) { return 1; }
    return 0;
}
"#;

/// Build `CHURN` with the given flag and return `(exit code, stderr)`.
fn build_and_run(alloc_stats: bool, tag: &str) -> (Option<i32>, String) {
    let out_dir = std::env::temp_dir().join("axle_alloc_stats");
    let _ = std::fs::create_dir_all(&out_dir);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let exe = out_dir.join(if cfg!(windows) {
        format!("churn_{tag}_{}_{nonce}.exe", std::process::id())
    } else {
        format!("churn_{tag}_{}_{nonce}", std::process::id())
    });
    let opts = PipelineOptions {
        opt_level: OptLevel::O2,
        alloc_stats,
        ..Default::default()
    };
    let src_name = workspace_root().join("tests/alloc_stats_churn.axle");
    compile_to_binary_with_opts(
        CHURN,
        &src_name.to_string_lossy(),
        &exe.to_string_lossy(),
        opts,
    )
    .unwrap_or_else(|()| panic!("compile failed with alloc_stats={alloc_stats}"));
    let out = Command::new(&exe)
        .output()
        .unwrap_or_else(|e| panic!("spawn {}: {e}", exe.display()));
    let _ = std::fs::remove_file(&exe);
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Read `key=<u64>` out of the report line.
fn field(report: &str, key: &str) -> u64 {
    report
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix(&format!("{key}="))?.parse::<u64>().ok())
        .unwrap_or_else(|| panic!("no `{key}=` in report:\n{report}"))
}

/// The instrumented build reports a tally that matches what the program did:
/// one object per iteration — not the three it declares — and every one freed.
#[test]
fn test_alloc_stats_build_reports_the_programs_allocations() {
    let (code, stderr) = build_and_run(true, "on");
    assert_eq!(code, Some(0), "the program itself must still be correct");
    let report = stderr
        .lines()
        .find(|l| l.starts_with("axle-alloc-stats: allocs="))
        .unwrap_or_else(|| panic!("no tally on stderr:\n{stderr}"));

    let allocs = field(report, "allocs");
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
        "both children are folded into the parent, so the loop must allocate          well under three per iteration, got {allocs}: {report}"
    );
    // Nothing here leaks, so the two counters meet. A gap would be the finding,
    // which is exactly why `free` is redirected alongside the allocators.
    assert_eq!(
        field(report, "frees"),
        allocs,
        "every allocation is freed in this program: {report}"
    );
    assert!(field(report, "bytes") >= allocs, "{report}");
    assert!(
        stderr.contains("axle-alloc-stats: hist "),
        "the size histogram is half the answer:\n{stderr}"
    );
}

/// The half that keeps the instrumentation free: the same program, built
/// without the flag, says nothing. The counters are linked into every binary —
/// what must not happen is their being *reached*.
#[test]
fn test_plain_build_reports_nothing() {
    let (code, stderr) = build_and_run(false, "off");
    assert_eq!(code, Some(0));
    assert!(
        !stderr.contains("axle-alloc-stats"),
        "an ordinary build must not pay for, or print, the tally:\n{stderr}"
    );
}

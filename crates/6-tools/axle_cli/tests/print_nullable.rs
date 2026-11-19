//! What `print` writes for a `T | null` — checked against the actual bytes.
//!
//! The `tests/samples` harness compares an **exit code**, and every claim here
//! is about the text: whether a present value renders as itself and an absent
//! one as `null`. A sample alone would prove only that the program compiles
//! and returns 42, which the broken version also did for six of the eight
//! lines and could not do at all for the other two.
//!
//! Three regressions this file is written against, each a different arm:
//!
//! 1. **A tagged nullable read as a pointer.** `T | null` over a value
//!    primitive is a `{ i1, T }` pair; treating it as a pointer with `null`
//!    for a sentinel made `println(xs.get(0))` on an `ArrayList<i32>` — the
//!    most direct use of a container there is — an internal codegen error.
//! 2. **A pointer-shaped nullable printed through the wrong spec.** Reaching
//!    for `ptrtoint` + `%ld` rather than the inner type's own rule prints a
//!    `string | null` as its address. It compiles, it runs, and it answers a
//!    number.
//! 3. **The unsigned half taking the signed rendering.** A `u32 | null`
//!    holding four billion must not print as a negative number.
//!
//! The IR assertion at the end pins the *mechanism*: the two formats are
//! chosen by a `select`, not by a branch, because a format string carrying no
//! directive renders its literal and ignores its argument. A rewrite into two
//! calls under a branch would keep this file's text assertions green while
//! doubling every print site in the program.

use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{self, SystemTime};
use std::{env, fs};

use axle_cli::pipeline::{
    compile_emit_with_opts, compile_to_binary_with_opts, EmitKind, PipelineOptions,
};
use axle_codegen::OptLevel;

use scratch::ScratchExe;

/// Joined to the clock in a scratch name: two tests of one process can read the
/// same nanosecond, and would then write and read each other's file.
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[path = "integration/scratch.rs"]
mod scratch;

/// The sample this suite reads, under `tests/samples/compile_pass/`.
///
/// Reading the corpus rather than an inline string is deliberate: the shape is
/// compiled and run by the CONV-034 harness too, so an assertion here cannot
/// drift from a source nobody else checks.
const SAMPLE: &str = "stdlib/io/print_nullable.axle";

fn sample() -> (String, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .expect("the crate sits three deep under the workspace root")
        .join("tests/samples/compile_pass")
        .join(SAMPLE);
    let src = fs::read_to_string(&root)
        .unwrap_or_else(|e| panic!("sample {} is readable: {e}", root.display()));
    (src, root)
}

fn scratch_path(tag: &str, ext: &str) -> PathBuf {
    let dir = env::temp_dir().join("axle_print_nullable");
    let _ = fs::create_dir_all(&dir);
    let nanos = SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{nanos}_{sequence}");
    dir.join(format!("{}_{}_{}.{}", tag, process::id(), nonce, ext))
}

/// Compile the sample at `opt` and return `(stdout lines, exit code)`.
fn run_at(opt: OptLevel) -> (Vec<String>, Option<i32>) {
    let (src, path) = sample();
    let exe = ScratchExe::new(scratch_path("exe", "exe"));
    let opts = PipelineOptions {
        opt_level: opt,
        ..Default::default()
    };
    compile_to_binary_with_opts(
        &src,
        &path.to_string_lossy(),
        &exe.path().to_string_lossy(),
        opts,
    )
    .unwrap_or_else(|_| panic!("compiling {SAMPLE} to a binary at {opt:?}"));
    let out = Command::new(exe.path())
        .output()
        .expect("the sample binary runs");
    let lines = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim_end)
        .map(str::to_owned)
        .collect();
    (lines, out.status.code())
}

/// What the sample must write, in order.
///
/// Every line is one of the two arms crossed with one of present / absent, and
/// the ones that are *values* are on the half of their range where a wrong
/// rendering shows: `4000000000` prints as `-294967296` through the signed
/// path, and `here` prints as an address through the pointer path.
const EXPECTED: &[&str] = &[
    "5",          // tagged, present, signed
    "null",       // tagged, absent
    "4000000000", // tagged, present, unsigned — not -294967296
    "null",       // tagged, absent, unsigned
    "null",       // pointer-shaped, absent
    "here",       // pointer-shaped, present — not its address
    "1.5",        // tagged, present, float — its own format
    "null",       // tagged, absent, float
];

#[test]
fn test_print_nullable_writes_the_value_or_null() {
    let (lines, code) = run_at(OptLevel::O2);
    assert_eq!(code, Some(42), "the sample's own guards passed");
    assert_eq!(lines, EXPECTED, "printed text");
}

/// The same at the floor. `-O0` runs none of the compiler's own rewrites, so a
/// rendering that depended on one — a fold that happened to produce a constant
/// of the right type — would differ here and nowhere else.
#[test]
fn test_print_nullable_renders_the_same_at_the_optimisation_floor() {
    let (lines, code) = run_at(OptLevel::O0);
    assert_eq!(code, Some(42));
    assert_eq!(lines, EXPECTED, "printed text at -O0");
}

/// The mechanism: one call per print site, with the format string selected.
///
/// Branching would be the obvious implementation and would pass every
/// assertion above. It would also double the call sites of every `print` in
/// every program, for a case that is a `select` between two constants.
#[test]
fn test_print_nullable_selects_the_format_rather_than_branching() {
    let (src, path) = sample();
    let out = scratch_path("ir", "ll");
    let opts = PipelineOptions {
        opt_level: OptLevel::O0,
        ..Default::default()
    };
    compile_emit_with_opts(
        &src,
        &path.to_string_lossy(),
        &out.to_string_lossy(),
        EmitKind::Llvm,
        opts,
    )
    .unwrap_or_else(|_| panic!("compiling {SAMPLE} to IR"));
    let ir = fs::read_to_string(&out).expect("emitted IR is readable");
    let _ = fs::remove_file(&out);

    let selects = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.contains("print.null.fmt"))
        .count();
    assert!(
        selects >= 6,
        "one format select per nullable print site; found {selects} in:\n{ir}"
    );
    assert!(
        ir.contains("print.is.null"),
        "the absent test is emitted; IR was:\n{ir}"
    );
}

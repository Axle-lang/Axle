//! `-O3` compile-and-run guard for path-aware struct-field TBAA.
//!
//! The dynamic `compile_pass` harness ([`crate::samples`]) builds every
//! sample at the pipeline default (`O0`), where LLVM runs no aliasing
//! passes. Path-aware `!tbaa` (`axle_codegen::…::metadata::tbaa`) only
//! *acts* once GVN / LICM / DSE / the vectoriser consult it — at `O2+`.
//! A tree that falsely disjoins two fields, or breaks the containment
//! that a whole-aggregate access aliases every field under it, is a
//! silent miscompile `module.verify()` never catches: it surfaces only
//! as a wrong runtime result under optimisation.
//!
//! This module rebuilds a curated set of field-heavy samples at `O3` and
//! asserts each still exits `0`. `arena_nested_call_no_uaf` is the key
//! one: its arena-resident `Pair` keeps real memory field loads/stores
//! to the last, so its emitted IR actually carries the `axle_struct.*`
//! field tags this feature adds — a broken tree would reorder across a
//! real dependence and flip the exit code.
//!
//! `http_loopback_chunked` is the second: it is where a wrong tag was
//! actually caught, it crosses the stdlib's per-module merge (which is
//! what made the id-keyed label ambiguous in the first place), and it
//! asserts on reassembled *content* rather than on a length.

use std::path::Path;
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{self, SystemTime};
use std::{env, fs};

use axle_cli::pipeline::{compile_to_binary_with_opts, PipelineOptions};
use axle_codegen::OptLevel;

use super::run::{run_under_watchdog, RunOutcome, RUN_TIMEOUT};
use super::support::workspace_root;

/// Joined to the clock in a scratch name: two tests of one process can read the
/// same nanosecond, and would then write and read each other's file.
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Samples (relative to `tests/samples/compile_pass/`) that exercise
/// struct-field access — value-struct disjointness, class fields behind
/// a pointer, and whole-aggregate-vs-field containment. Every one
/// declares `// EXPECTED_EXIT: 0`.
const FIELD_SAMPLES: &[&str] = &[
    "optimize/tbaa_field_path.axle",
    "memory/arena_nested_call_no_uaf.axle",
    "memory/arena_for_of_per_iteration.axle",
    "structs/edge_field_accumulator_loop.axle",
    "structs/edge_nested_whole_field_replace_then_read.axle",
    "structs/value_copy_independence.axle",
    // The tag is keyed on a `TypeId`, which is minted per compilation: after
    // the stdlib's per-module blobs are merged, one tag can name two classes,
    // so `HttpBody.len` comes back as another object's bytes — at `-O3` and
    // only at `-O3`. This sample also drives the chunked reader, whose
    // reassembly hands one buffer from a `LineRead` to the next across loop
    // iterations: a lost dependence there is content, not a crash, which is
    // what the body assertion reads.
    "net/http_loopback_chunked.axle",
];

/// Compile `sample` at `-O3` and return its exit code, or a descriptive
/// error string on a compile / spawn failure.
fn build_o3_and_run(sample: &Path) -> Result<Option<i32>, String> {
    let source =
        fs::read_to_string(sample).map_err(|e| format!("read {}: {e}", sample.display()))?;
    let stem = sample
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("tbaa_o3");
    let out_dir = env::temp_dir().join("axle_tbaa_o3");
    let _ = fs::create_dir_all(&out_dir);
    let nanos = SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{nanos}_{sequence}");
    let exe_name = if cfg!(windows) {
        format!("{stem}_{}_{nonce}.exe", process::id())
    } else {
        format!("{stem}_{}_{nonce}", process::id())
    };
    let exe = out_dir.join(exe_name);
    let opts = PipelineOptions {
        opt_level: OptLevel::O3,
        ..Default::default()
    };
    compile_to_binary_with_opts(
        &source,
        &sample.to_string_lossy(),
        &exe.to_string_lossy(),
        opts,
    )
    .map_err(|()| format!("O3 compile failed for {}", sample.display()))?;
    let outcome = run_under_watchdog(&exe, RUN_TIMEOUT);
    let _ = fs::remove_file(&exe);
    match outcome {
        RunOutcome::Exited { code, .. } => Ok(code),
        // A sample that does not terminate is a failure with a name, not a
        // suite that stops.
        RunOutcome::TimedOut => Err(format!(
            "{} did not terminate within {}s and was killed",
            sample.display(),
            RUN_TIMEOUT.as_secs()
        )),
    }
}

/// Every curated field sample must still exit `0` when built at `-O3`,
/// where LLVM's aliasing passes consult the path-aware `!tbaa`. A wrong
/// disjointness / broken containment would corrupt an argc-seeded result
/// and flip the exit code — the miscompile tripwire.
#[test]
fn field_tbaa_samples_run_correctly_at_o3() {
    let base = workspace_root().join("tests/samples/compile_pass");
    let mut failures: Vec<String> = Vec::new();
    for rel in FIELD_SAMPLES {
        let path = base.join(rel);
        match build_o3_and_run(&path) {
            Ok(Some(0)) => {}
            Ok(other) => failures.push(format!("{rel}: expected exit 0 at -O3, got {other:?}")),
            Err(e) => failures.push(e),
        }
    }
    assert!(
        failures.is_empty(),
        "path-aware TBAA -O3 miscompile guard failed:\n{}",
        failures.join("\n")
    );
}

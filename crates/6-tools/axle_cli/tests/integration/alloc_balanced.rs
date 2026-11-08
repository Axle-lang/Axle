//! The marked corpus, counted — every `// ALLOC_BALANCED` sample releases
//! exactly what it allocates.
//!
//! The sample corpus asserts exit codes. A **leak** does not change one: the
//! program answers correctly and returns, and nothing anywhere goes red. A
//! **double free** changes one only when it reaches the allocator and the
//! allocator happens to notice — a refcount lowered twice, a buffer handed
//! back through two different plans, and a free the allocator absorbs are all
//! invisible to it. So the corpus, which is the language's executable
//! contract, is silent about the half of memory management that is not
//! observable in an answer.
//!
//! This is that half, read off the counter the runtime already has. A sample
//! carries `// ALLOC_BALANCED` when its allocations and its releases were
//! measured equal; the marker is what makes the claim per-sample rather than
//! global, because plenty of shapes in the corpus legitimately leak
//! (an unwind path, an escape, an abandoned buffer no name reaches) and
//! pinning those as balanced would be pinning a bug.
//!
//! What a marker is worth, and what it is not: `allocs == frees` is a
//! **count**, not a pairing. It cannot see a program that frees the wrong
//! block as many times as it allocates. It sees every shortfall and every
//! excess, which is what a leak and a double free are, and that is the reading
//! this file is for.
//!
//! One family is deliberately unmarked, and it is worth naming so the next
//! reader does not add it back: a string-heavy sample reports **more releases
//! than allocations** — one measured 12 against a million. That is not a
//! double free. A pooled or interned string is allocated through a path the
//! redirect does not cover and released through one it does, so the two
//! counters are counting different populations and their difference means
//! nothing. Telling that apart needs the `foreign_frees` reading the counter
//! does not yet have; until then those samples assert their exit code and no
//! more.

use std::fs;
use std::path::{Path, PathBuf};

use axle_common::abi::alloc_report::{ALLOCS, FREES};

use super::alloc_stats::{build_source_and_run, field, is_tally_line};
use super::support::workspace_root;

/// The header a sample writes to enter this sweep — a line of its own.
const MARKER: &str = "// ALLOC_BALANCED";

/// Whether a sample opts into the sweep: [`MARKER`] alone on a line, trimmed.
///
/// Not a substring test. A sample may *mention* the marker in prose — several
/// say in their header that they deliberately do not carry it, and give the
/// reason — and a sample swept in by its own disclaimer is then failed for a
/// balance it never claimed. The claim is a line, so the reading is one.
fn is_marked(source: &str) -> bool {
    source.lines().any(|line| line.trim() == MARKER)
}

/// A floor on how many samples must carry the marker.
///
/// Not a target — the point is that a refactor which quietly stops finding
/// them, or a marker accidentally deleted from most of the corpus, leaves this
/// test green over nothing. It is the same non-vacuity the counted matrix
/// asserts per case, asserted once for the sweep.
const MARKED_FLOOR: usize = 90;

/// Every `.axle` under `tests/samples/compile_pass` carrying [`MARKER`].
fn marked_samples() -> Vec<PathBuf> {
    let root = workspace_root()
        .join("tests")
        .join("samples")
        .join("compile_pass");
    let mut out = Vec::new();
    collect(&root, &mut out);
    out.sort();
    out
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "axle")
            && fs::read_to_string(&path).is_ok_and(|s| is_marked(&s))
        {
            out.push(path);
        }
    }
}

/// The `allocs` / `frees` a stats build of `source` reported, or `None` when
/// it counted no allocation or left without reporting.
///
/// A zero tally is not a failure: a sample whose allocations all fold away —
/// promoted to the stack, folded into a parent — or happen inside the runtime
/// allocates nothing the counter reaches, and has nothing to be unbalanced
/// about. That a measured build always reports is `alloc_stats`'s to assert.
fn tally_of(source: &str, tag: &str) -> Option<(u64, u64)> {
    let (_, stderr) = build_source_and_run(source, true, tag);
    let report = stderr.lines().find(|line| is_tally_line(line))?;
    let allocs = field(report, ALLOCS);
    (allocs > 0).then(|| (allocs, field(report, FREES)))
}

/// Every marked sample releases exactly what it allocates.
#[test]
#[ignore = "whole-corpus sweep: builds every marked sample with the allocation counter; run with `cargo test -p axle_cli --test integration -- --ignored`"]
fn every_marked_sample_releases_what_it_allocates() {
    let samples = marked_samples();
    assert!(
        samples.len() >= MARKED_FLOOR,
        "only {} sample(s) carry `{MARKER}` — the sweep would be green over \
         almost nothing. Either the marker was dropped from the corpus, or \
         this floor needs a deliberate change.",
        samples.len()
    );

    let mut failures = Vec::new();
    let mut observed_allocations = 0u64;
    for path in &samples {
        let name = path
            .strip_prefix(workspace_root())
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        let Ok(source) = fs::read_to_string(path) else {
            failures.push(format!("{name}: unreadable"));
            continue;
        };
        let tag = format!(
            "balanced_{}",
            path.file_stem().unwrap_or_default().to_string_lossy()
        );
        // `None` is not a failure: every allocation folded away, so there is
        // nothing to be unbalanced about — see `tally_of`.
        if let Some((allocs, frees)) = tally_of(&source, &tag) {
            observed_allocations += allocs;
            if allocs != frees {
                failures.push(format!("{name}: {allocs} allocations, {frees} releases"));
            }
        }
    }

    assert!(
        observed_allocations > 0,
        "the sweep counted zero allocations across {} marked samples, so it \
         proved nothing about any of them",
        samples.len()
    );
    assert!(
        failures.is_empty(),
        "{} marked sample(s) do not release what they allocate. A shortfall is \
         a leak, an excess is a release too many — neither shows in an exit \
         code, which is why the marker exists:\n{:#?}",
        failures.len(),
        failures
    );
}

/// The reading of [`MARKER`] itself.
mod marker {
    use super::{is_marked, MARKER};

    /// The marker is read as a line of its own, whitespace aside.
    #[test]
    fn test_is_marked_reads_a_line_of_its_own() {
        assert!(is_marked(
            "// EXPECTED_EXIT: 0\n// ALLOC_BALANCED\nfn main() : i32 { return 0; }\n"
        ));
        assert!(is_marked("  // ALLOC_BALANCED  \n"));
    }

    /// A sample that only *talks about* the marker — to say it deliberately
    /// does not carry it — is not swept in. One such sample exists in the
    /// corpus, and the substring reading it replaced failed it for a balance
    /// it never claimed.
    #[test]
    fn test_is_marked_ignores_a_mention_in_prose() {
        assert!(!is_marked("// No `// ALLOC_BALANCED` marker, deliberately: a string pool counts two populations.\n"));
        assert!(!is_marked(
            "// ALLOC_BALANCED is what reads it, not the exit code.\n"
        ));
        assert!(!is_marked("fn main() : i32 { return 0; }\n"));
    }

    /// The prefix the sweep's own header carries is not the marker.
    #[test]
    fn test_is_marked_refuses_a_longer_line_that_starts_the_same() {
        assert!(!is_marked(&format!(
            "// {} — but only for this one\n",
            MARKER
        )));
    }
}

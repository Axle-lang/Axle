//! Shared fixtures for the sema integration harnesses.
//!
//! Two of them read the same corpus under the same stdlib metadata — the
//! declared pass/fail contract (`samples.rs`) and the optimisation-independence
//! of diagnostics (`transform_independence.rs`) — and a second copy of either
//! helper is a second place for the corpus walk to drift or for the metadata
//! merge to be forgotten. The merge in particular is load-bearing and silent
//! when missed: without the runtime blob, every user `extends Exception` reports
//! `E0014 Undefined type` and a harness that built its own metadata would
//! measure that instead of what it meant to.

use std::path::PathBuf;
use std::{fs, mem};

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;

use axle_sema::{analyze_with_opts, AnalyzeOptions};

/// The workspace's `tests/samples` directory.
///
/// A crate lives three deep — `crates/<subsystem>/<crate>` — so three
/// `.parent()` hops reach the workspace root. Two hops land on `crates/`, whose
/// `tests/samples` does not exist: a runner rooted there finds zero samples and
/// passes vacuously.
pub fn samples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate dir has a subsystem parent")
        .parent()
        .expect("subsystem dir has a crates parent")
        .parent()
        .expect("crates dir has a workspace-root parent")
        .join("tests/samples")
}

fn collect_recursive(dir: &PathBuf, samples: &mut Vec<(String, PathBuf)>, base: &PathBuf) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_file() && path.extension().map(|ext| ext == "axle").unwrap_or(false) {
                let relative = path
                    .strip_prefix(base)
                    .expect("a walked path starts at the base")
                    .to_string_lossy()
                    .to_string();
                samples.push((relative, path));
            } else if path.is_dir() {
                collect_recursive(&path, samples, base);
            }
        }
    }
}

/// Every `.axle` under `tests/samples`, as `(path relative to the corpus root,
/// absolute path)`, sorted by that relative path so a run is reproducible.
///
/// Asserts on a missing directory and on an empty result rather than returning
/// nothing: either would let the caller pass having tested zero samples, and an
/// empty CONV-034 corpus certifies nothing.
pub fn collect_samples() -> Vec<(String, PathBuf)> {
    let dir = samples_dir();
    assert!(
        dir.exists(),
        "samples directory {dir:?} does not exist — the runner would otherwise \
         test zero samples and pass vacuously (CONV-034)"
    );
    let mut samples = vec![];
    collect_recursive(&dir, &mut samples, &dir);
    samples.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        !samples.is_empty(),
        "no `.axle` samples found under {dir:?} — the CONV-034 corpus must not \
         be empty"
    );
    samples
}

/// Whether a corpus-relative sample path must analyse cleanly (`Some(true)`),
/// must be rejected (`Some(false)`), or is outside the declared contract and
/// skipped (`None` — `pending_features`, scratch folders).
pub fn expect_pass(relative: &str) -> Option<bool> {
    if relative.starts_with("compile_pass") {
        Some(true)
    } else if relative.starts_with("compile_fail") {
        Some(false)
    } else {
        None
    }
}

/// The real stdlib metadata, with the runtime blob merged in front of it — the
/// same merge the CLI performs.
///
/// The runtime modules go first so the throwable root (`Exception`, declared in
/// `axle_runtime/axle/lang.axle`) is resolvable at class-declaration time; a user-declared
/// `MyError extends Exception` otherwise fails to resolve its base.
pub fn stdlib_metadata() -> StdlibMetadata {
    let mut meta =
        StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA).expect("stdlib_meta.bin must decode");
    if !axle_runtime::RUNTIME_METADATA.is_empty() {
        if let Ok(runtime) = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA) {
            let mut modules = runtime.modules;
            modules.extend(mem::take(&mut meta.modules));
            meta.modules = modules;
        }
    }
    meta
}

/// `source` lexed, parsed and analysed under `meta`, or `None` when any stage
/// refuses it.
///
/// Allowed unused: each harness compiles this module on its own, and the ones
/// that only walk the corpus never lower a source themselves.
#[allow(dead_code)]
pub fn lowered(source: &str, meta: &StdlibMetadata) -> Option<HirProgram> {
    let tokens = axle_lexer::tokenize(source).ok()?;
    let program = axle_parser::parse(tokens).ok()?;
    analyze_with_opts(&program, AnalyzeOptions::with_stdlib(meta)).ok()
}

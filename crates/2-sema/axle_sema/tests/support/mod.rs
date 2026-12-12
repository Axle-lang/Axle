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

use std::path::{Path, PathBuf};
use std::{fs, mem};

use axle_ast::program::Program;
use axle_hir::program::HirProgram;
use axle_hir_exports::StdlibMetadata;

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

/// The `compile_pass` sample `relative` at `path`, read and parsed.
///
/// Panics naming the sample when it does not read, lex or parse. The contract
/// says it compiles (`samples.rs` holds it to that), and a sweep that skipped it
/// would count its floor over the samples left, so a broken sample would leave
/// every sweep it belongs to without a word.
///
/// Allowed unused: each harness compiles this module on its own.
#[allow(dead_code)]
pub fn parsed_pass_sample(relative: &str, path: &Path) -> Program {
    let source = fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("compile_pass sample {relative} does not read: {e}"));
    let tokens = axle_lexer::tokenize(&source)
        .unwrap_or_else(|e| panic!("compile_pass sample {relative} does not lex: {e:?}"));
    axle_parser::parse(tokens)
        .unwrap_or_else(|e| panic!("compile_pass sample {relative} does not parse: {e:?}"))
}

/// The `compile_pass` sample `relative` at `path`, analysed under `meta` to its
/// final program. Panics naming the sample at any stage that refuses it, for the
/// reason [`parsed_pass_sample`] states.
///
/// Allowed unused: each harness compiles this module on its own.
#[allow(dead_code)]
pub fn lowered_pass_sample(relative: &str, path: &Path, meta: &StdlibMetadata) -> HirProgram {
    let program = parsed_pass_sample(relative, path);
    analyze_with_opts(&program, AnalyzeOptions::with_stdlib(meta))
        .unwrap_or_else(|e| panic!("compile_pass sample {relative} does not analyse: {e:?}"))
}

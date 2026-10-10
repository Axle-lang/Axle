//! The front-end harness the IR-shape gates share: compile one Axle source to
//! the module **as codegen wrote it**, and sweep the `compile_pass` corpus
//! with it.
//!
//! Shared because an IR-shape property is only worth asserting against the
//! real front end — a hand-built `HirProgram` proves agreement with the test
//! author's model of sema, not with sema. Each gate file then holds only the
//! scanner for the shape it is about.
//!
//! `dead_code` is allowed module-wide: cargo compiles each `tests/*.rs` as its
//! own crate, so a helper only one gate file calls is unused in the others.

#![allow(dead_code)]

use std::path::PathBuf;
use std::{fs, mem};

use axle_hir::stdlib_metadata::StdlibMetadata;

use axle_codegen::{Compiler, OptLevel};
use axle_lexer::tokenize;
use axle_parser::Parser;
use axle_sema::{analyze_with_opts, AnalyzeOptions};

/// A corpus sweep that inspected almost nothing would pass vacuously, so the
/// sweeps assert they saw at least this many samples. Well under the real
/// count — this is a "the walk collapsed" tripwire, not a sample census.
pub const MIN_SWEPT_SAMPLES: usize = 500;

/// The stdlib + runtime metadata merge the CLI performs, so a sample that
/// `use`s a stdlib symbol reaches codegen with a resolved target instead of
/// the `OpaqueImport` sentinel codegen refuses.
pub fn merged_stdlib_metadata() -> StdlibMetadata {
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

/// Drive one Axle source through the real front end (lex → parse → sema) and
/// emit the module **as codegen wrote it**, before the pass pipeline.
///
/// Returns the failing stage's name on the error path rather than a bare
/// `None`: a test that cannot tell "this source emitted no GEP" from "this
/// source never reached codegen" certifies nothing.
pub fn raw_ir_of(source: &str, meta: &StdlibMetadata) -> Result<String, String> {
    let tokens = tokenize(source).map_err(|_| "lexer".to_string())?;
    let program = Parser::new(tokens)
        .parse_program()
        .map_err(|_| "parser".to_string())?;
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(meta)).map_err(|_| "sema")?;
    Compiler::new("engine_gate")
        .compile_hir_to_ir_str_raw(&hir)
        .map_err(|e| format!("codegen: {e:?}"))
}

/// Drive one Axle source through the real front end (lex → parse → sema) and
/// emit the module **after** the pass pipeline for `level`.
///
/// The counterpart of [`raw_ir_of`] on the other side of `run_passes`: it is
/// the module LLVM would optimise, at a level the caller names. The front end
/// is level-independent, so compiling one source at two levels and diffing the
/// two modules isolates the IR pipeline — the `-O0` / `-O1` gate reads it that
/// way.
pub fn ir_of_at_level(
    source: &str,
    meta: &StdlibMetadata,
    level: OptLevel,
) -> Result<String, String> {
    let tokens = tokenize(source).map_err(|_| "lexer".to_string())?;
    let program = Parser::new(tokens)
        .parse_program()
        .map_err(|_| "parser".to_string())?;
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(meta)).map_err(|_| "sema")?;
    Compiler::new("engine_gate")
        .with_opt_level(level)
        .compile_hir_to_ir_str(&hir)
        .map_err(|e| format!("codegen: {e:?}"))
}

/// The workspace `tests/samples` directory. A crate lives three deep
/// (`crates/<subsystem>/<crate>`), so three `.parent()` hops reach the root.
pub fn samples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate dir has a subsystem parent")
        .parent()
        .expect("subsystem dir has a crates parent")
        .parent()
        .expect("crates dir has a workspace-root parent")
        .join("tests/samples/compile_pass")
}

pub fn collect_axle_sources(dir: &PathBuf, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.is_dir() {
            collect_axle_sources(&path, out);
        } else if path.extension().map(|e| e == "axle").unwrap_or(false) {
            out.push(path);
        }
    }
}

/// Compile every `compile_pass` sample and hand each raw module to `check`.
/// Samples that do not reach codegen are reported, never skipped silently —
/// `tests/samples.rs` owns the "every compile_pass sample compiles" contract,
/// and a sweep that quietly dropped them would report a clean IR it never saw.
pub fn sweep_corpus(check: impl Fn(&str, &str)) {
    let dir = samples_dir();
    assert!(dir.exists(), "sample corpus {dir:?} does not exist");
    let mut paths = Vec::new();
    collect_axle_sources(&dir, &mut paths);
    paths.sort();

    let meta = merged_stdlib_metadata();
    let mut swept = 0;
    let mut unreached = Vec::new();
    for path in paths {
        let name = path
            .strip_prefix(&dir)
            .unwrap_or(path.as_path())
            .to_string_lossy()
            .to_string();
        let Ok(source) = fs::read_to_string(&path) else {
            unreached.push(format!("{name} (unreadable)"));
            continue;
        };
        match raw_ir_of(&source, &meta) {
            Ok(ir) => {
                check(&name, &ir);
                swept += 1;
            }
            Err(stage) => unreached.push(format!("{name} ({stage})")),
        }
    }
    assert!(
        unreached.is_empty(),
        "every compile_pass sample must reach codegen; these did not: {unreached:#?}"
    );
    assert!(
        swept >= MIN_SWEPT_SAMPLES,
        "the sweep inspected only {swept} samples (< {MIN_SWEPT_SAMPLES}) — the \
         corpus walk collapsed and the gate would pass vacuously"
    );
}

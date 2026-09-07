//! IR-shape gates for the two kernel engines codegen drives rather than
//! re-implements: the guarded GEP family (`element_gep` / `byte_gep`) and the
//! φ builders (`Diamond::seal`, `PhiSeal`).
//!
//! Both properties are only observable in the *emitted* IR, so both are
//! asserted on the pre-optimisation module (`compile_hir_to_ir_str_raw`):
//! the `-O0` pass pipeline already runs `mem2reg` + `simplifycfg`, which
//! rewrites φ nodes and folds address arithmetic, and would therefore hide
//! exactly what is under test.
//!
//! The gates:
//!
//! * **Every `getelementptr` carries `inbounds`.** Dropping `inbounds`
//!   costs the address folding it enables, so a non-`inbounds` GEP means a
//!   site whose bounds fact is missing — not a site that spells its GEP
//!   differently. Codegen carries no emitter for the bare form.
//! * **Every `phi` carries at least one incoming.** A zero-incoming φ is
//!   invalid IR that only `module.verify()` catches downstream; it is what
//!   an abandoned `PhiSeal` and a mis-mapped dead diamond branch both
//!   produce.
//!
//! Each gate runs twice: once on a focused source that names the shapes it
//! exercises, once over the whole `compile_pass` corpus so the emitters no
//! focused source reaches (string concat, array concat, join, arena, the
//! loop idioms) are covered too.

use std::fs;
use std::path::PathBuf;

use axle_codegen::Compiler;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_lexer::tokenize;
use axle_parser::Parser;
use axle_sema::{analyze_with_opts, AnalyzeOptions};

/// A corpus sweep that inspected almost nothing would pass vacuously, so the
/// sweeps assert they saw at least this many samples. Well under the real
/// count — this is a "the walk collapsed" tripwire, not a sample census.
const MIN_SWEPT_SAMPLES: usize = 500;

/// Same for the shapes: a source that emitted no GEP / no φ at all proves
/// nothing about how GEPs / φs are emitted.
const MIN_SHAPES_OBSERVED: usize = 1;

/// The stdlib + runtime metadata merge the CLI performs, so a sample that
/// `use`s a stdlib symbol reaches codegen with a resolved target instead of
/// the `OpaqueImport` sentinel codegen refuses.
fn merged_stdlib_metadata() -> StdlibMetadata {
    let mut meta =
        StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA).expect("stdlib_meta.bin must decode");
    if !axle_runtime::RUNTIME_METADATA.is_empty() {
        if let Ok(runtime) = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA) {
            let mut modules = runtime.modules;
            modules.extend(std::mem::take(&mut meta.modules));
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
fn raw_ir_of(source: &str, meta: &StdlibMetadata) -> Result<String, String> {
    let tokens = tokenize(source).map_err(|_| "lexer".to_string())?;
    let program = Parser::new(tokens)
        .parse_program()
        .map_err(|_| "parser".to_string())?;
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(meta)).map_err(|_| "sema")?;
    Compiler::new("engine_gate")
        .compile_hir_to_ir_str_raw(&hir)
        .map_err(|e| format!("codegen: {e:?}"))
}

/// Every `getelementptr` in `ir` that is missing the `inbounds` keyword,
/// paired with the count of GEPs seen — the caller needs both to tell a
/// clean module from one that emitted no GEP at all.
fn non_inbounds_geps(ir: &str) -> (usize, Vec<String>) {
    let mut seen = 0;
    let mut bare = Vec::new();
    for line in ir.lines() {
        if !line.contains("getelementptr") {
            continue;
        }
        // `ptrtoint (ptr getelementptr (%T, ptr null, i32 1) to i64)` is
        // LLVM's constant size-of idiom, not an address computation: the base
        // is deliberately null and one element past it is exactly the value
        // being read. `inbounds` there would assert the offset stays inside an
        // allocation that does not exist, which is poison — so the idiom is
        // outside what this gate is about.
        if line.contains("ptr null") {
            continue;
        }
        // The gather prefetch's address, and the one place a bare GEP is the
        // *correct* emission rather than a missing claim. It is never
        // dereferenced — it is handed to `llvm.prefetch`, which drops an
        // out-of-range address in hardware — and the index reaching it came out
        // of the program's own data. Under `inbounds` LLVM may assume that
        // index is in range and fold against the assumption, including deleting
        // the bounds check the *real* access still needs: a clean trap becomes
        // a wrong read, `PREFETCH_DISTANCE` iterations early. Recognised by the
        // label `mem/prefetch.rs` gives it (`labels::LL_PREFETCH_IDX`), so a
        // bare GEP anywhere else is still a finding.
        if line.contains("%prefetch.idx") {
            continue;
        }
        // The one address the language cannot promise anything about: a raw
        // `ptr<T>` or a scalar `HeapOwned<T>` addressed as a buffer has no
        // length, so nothing bounds the index. `inbounds` there would let the
        // optimiser fold against a range nobody established. `mem/index/gep.rs`
        // names it `labels::LL_UNBOUNDED_INDEX_GEP` precisely so this gate can
        // exempt the decided omission and still report a dropped one anywhere
        // else.
        if line.contains("idx.unbounded") {
            continue;
        }
        seen += 1;
        // Checked as a bare keyword rather than as `getelementptr inbounds`:
        // LLVM prints the flag group (`inbounds nuw nusw`) in its own order,
        // and a gate written against one spelling of the formatted output is
        // a gate that stops looking the day the printer changes.
        if !line.contains("inbounds") {
            bare.push(line.trim().to_string());
        }
    }
    (seen, bare)
}

/// Every `phi` in `ir` with no incoming edge, paired with the count of φs
/// seen. LLVM prints each incoming as a `[ value, %block ]` group, so a φ
/// line with no `[` carries none.
fn empty_phis(ir: &str) -> (usize, Vec<String>) {
    let mut seen = 0;
    let mut empty = Vec::new();
    for line in ir.lines() {
        let trimmed = line.trim_start();
        // Match the instruction, not the word: `%x = phi i32 [ … ]`.
        if !trimmed.contains("= phi ") {
            continue;
        }
        seen += 1;
        if !trimmed.contains('[') {
            empty.push(trimmed.to_string());
        }
    }
    (seen, empty)
}

/// The workspace `tests/samples` directory. A crate lives three deep
/// (`crates/<subsystem>/<crate>`), so three `.parent()` hops reach the root.
fn samples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate dir has a subsystem parent")
        .parent()
        .expect("subsystem dir has a crates parent")
        .parent()
        .expect("crates dir has a workspace-root parent")
        .join("tests/samples/compile_pass")
}

fn collect_axle_sources(dir: &PathBuf, out: &mut Vec<PathBuf>) {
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
fn sweep_corpus(check: impl Fn(&str, &str)) {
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

/// The three heap/stack array address computations — the malloc'd buffer's
/// user pointer (a byte step past the `[capacity|length]` header), a heap
/// literal's element stores, and a stack `[N x T]` literal's inline
/// `[0, i]` slots — all carry `inbounds`.
#[test]
fn test_array_addressing_program_emits_only_inbounds_geps() {
    let source = r#"
fn main() : i32 {
    let heap_literal : i32[] = [11, 22, 33];
    let malloced : i32[] = malloc<i32>(4);
    malloced[0] = heap_literal[0];
    malloced[3] = heap_literal[2];
    let stack : i32[4] = i32[4];
    stack[2] = malloced[3];
    return stack[2] - 33;
}
"#;
    let ir = raw_ir_of(source, &merged_stdlib_metadata()).expect("the source must reach codegen");
    let (seen, bare) = non_inbounds_geps(&ir);
    assert!(
        seen >= MIN_SHAPES_OBSERVED,
        "the array program emitted no GEP at all — the gate would pass vacuously"
    );
    assert!(
        bare.is_empty(),
        "every emitted GEP must carry `inbounds`; these did not: {bare:#?}"
    );
}

/// A short-circuit `&&` joins two branches at a merge block; the join may
/// not leave a φ without incomings.
#[test]
fn test_branch_join_program_emits_no_empty_phi() {
    let source = r#"
fn pick(flag : bool, a : i32, b : i32) : i32 {
    if (flag && a > b) {
        return a;
    }
    return b;
}

fn main() : i32 {
    let x : i32 = pick(true, 3, 1);
    let y : i32 = pick(false, 3, 1);
    return x - y - 2;
}
"#;
    let ir = raw_ir_of(source, &merged_stdlib_metadata()).expect("the source must reach codegen");
    let (seen, empty) = empty_phis(&ir);
    assert!(
        seen >= MIN_SHAPES_OBSERVED,
        "the branch-join program emitted no phi at all — the gate would pass vacuously"
    );
    assert!(
        empty.is_empty(),
        "a phi with no incoming is invalid IR; these have none: {empty:#?}"
    );
}

/// Both properties over every emitter and every join the corpus reaches —
/// string concat, array concat, the join loop, the arena fast/slow merge,
/// `Shared::try_unwrap`, the await timeout merge, the spawn thunk's
/// boxed/throw join, the loop idioms, the loop-header induction φ.
///
/// One sweep for both gates: compiling 950 samples is the expensive half,
/// and scanning the module twice is free next to it.
#[test]
fn test_compile_pass_corpus_emits_only_inbounds_geps_and_no_empty_phi() {
    sweep_corpus(|name, ir| {
        let (_, bare) = non_inbounds_geps(ir);
        assert!(
            bare.is_empty(),
            "{name}: every emitted GEP must carry `inbounds`; these did not: {bare:#?}"
        );
        let (_, empty) = empty_phis(ir);
        assert!(
            empty.is_empty(),
            "{name}: a phi with no incoming is invalid IR; these have none: {empty:#?}"
        );
    });
}

/// The error path of the harness itself. A source the front end rejects must
/// come back as a named failure, never as an empty-but-successful module —
/// otherwise every gate above would report "no bad GEP found" on IR that was
/// never produced.
#[test]
fn test_raw_ir_of_source_the_front_end_rejects_reports_the_failing_stage() {
    let source = r#"
fn main() : i32 {
    return undefined_symbol_that_does_not_exist();
}
"#;
    let result = raw_ir_of(source, &merged_stdlib_metadata());
    assert!(
        result.is_err(),
        "a source calling an undeclared function must not reach a successful module"
    );
}

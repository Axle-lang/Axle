//! Audit `AXLE_SEMA_CODEGEN_REARCHITECTURE (2).md` §7 Phase 5 +
//! roadmap `codegen-bascule.md` C.HIR.11. Compiles every
//! `tests/samples/compile_pass/*.axle` through both codegens
//! (AST via `Compiler::compile_to_ir`, HIR via
//! `Compiler::compile_hir_to_ir`) and reports which samples fail
//! on the HIR path. The goal isn't byte-equal IR — label
//! numbering + pass-ordering inevitably differs — but a clean
//! "HIR produces verifying LLVM IR" for every file in the
//! sample set. That's the hard prerequisite for C.HIR.12's
//! production flip.
//!
//! Failing samples emit their error list in the test output.
//! The assertion message at the bottom summarizes the totals so
//! CI keeps the invariant visible.

use axle_ast::tokenize_with_source;
use axle_codegen::Compiler;
use axle_common::SourceMap;
use axle_hir::stdlib_metadata::StdlibMetadata;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn collect_axle_files(dir: &PathBuf) -> Vec<PathBuf> {
    let mut files = vec![];
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().map(|x| x == "axle").unwrap_or(false) {
                files.push(path);
            } else if path.is_dir() {
                files.extend(collect_axle_files(&path));
            }
        }
    }
    files.sort();
    files
}

fn stdlib_metadata() -> &'static StdlibMetadata {
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        bincode::deserialize(axle_stdlib::STDLIB_METADATA)
            .expect("embedded stdlib_meta.bin must deserialize")
    })
}

fn compile_both(source: &str, name: &str) -> (Result<String, String>, Result<String, String>) {
    // Common lex + parse — shared between the two codegen paths.
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(name), source.to_string());
    let tokens = match tokenize_with_source(source, source_id) {
        Ok(t) => t,
        Err(e) => {
            let msg = format!("lex: {:?}", e);
            return (Err(msg.clone()), Err(msg));
        }
    };
    let program = match axle_parser::parse(tokens) {
        Ok(p) => p,
        Err(e) => {
            let msg = format!("parse: {:?}", e);
            return (Err(msg.clone()), Err(msg));
        }
    };
    let typed = match axle_sema::analyze_with_stdlib(&program, stdlib_metadata().clone()) {
        Ok(t) => t,
        Err(e) => {
            let msg = format!("sema: {:?}", e);
            return (Err(msg.clone()), Err(msg));
        }
    };

    let ast_ir = Compiler::new(name)
        .compile_to_ir(&typed)
        .map_err(|errs| format!("ast_codegen: {:?}", errs));
    let hir_ir = Compiler::new(name)
        .compile_hir_to_ir(&typed)
        .map_err(|errs| format!("hir_codegen: {:?}", errs));
    (ast_ir, hir_ir)
}

#[test]
fn hir_codegen_lowers_every_compile_pass_sample() {
    let samples_dir = workspace_root().join("tests/samples/compile_pass");
    assert!(
        samples_dir.exists(),
        "samples dir not found at {:?}",
        samples_dir
    );
    let files = collect_axle_files(&samples_dir);
    assert!(!files.is_empty(), "no sample .axle files discovered");

    let mut ast_failures = Vec::new();
    let mut hir_failures = Vec::new();
    let mut both_ok = 0usize;

    for path in &files {
        let name = path
            .strip_prefix(&samples_dir)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let source = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("read {}: {}", name, e));
        let (ast, hir) = compile_both(&source, &name);
        match (&ast, &hir) {
            (Ok(_), Ok(_)) => {
                both_ok += 1;
                println!("✓ ast+hir: {}", name);
            }
            (Ok(_), Err(e)) => {
                hir_failures.push((name.clone(), e.clone()));
                println!("⚠ hir-only fail: {}\n    {}", name, e);
            }
            (Err(e), Ok(_)) => {
                ast_failures.push((name.clone(), e.clone()));
                println!("⚠ ast-only fail: {}\n    {}", name, e);
            }
            (Err(ea), Err(eh)) => {
                ast_failures.push((name.clone(), ea.clone()));
                hir_failures.push((name.clone(), eh.clone()));
                println!("✗ both fail: {}\n    ast: {}\n    hir: {}", name, ea, eh);
            }
        }
    }

    println!("\n====== HIR A/B SUMMARY ======");
    println!("  total samples: {}", files.len());
    println!("  both codegens OK: {}", both_ok);
    println!("  ast failures: {}", ast_failures.len());
    println!("  hir failures: {}", hir_failures.len());

    // Hard assert only on HIR: the AST path is legacy and isn't
    // the invariant under test. A sample that the AST rejects
    // too is a known-broken legacy case, not a regression here.
    // HIR must either verify or be tracked by a follow-up task.
    assert!(
        hir_failures.is_empty(),
        "HIR codegen failed on {}/{} sample programs: {:?}",
        hir_failures.len(),
        files.len(),
        hir_failures.iter().map(|(n, _)| n).collect::<Vec<_>>(),
    );
}

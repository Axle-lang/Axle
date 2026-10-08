//! Probe: which stdlib `.axle` modules successfully lower through
//! the HIR codegen? The same gate the `build.rs` emission phase
//! uses. Ignored by default — run with
//!
//!     cargo test -p axle_stdlib --test codegen_probe -- --ignored --nocapture

use std::fs;

use axle_codegen::Compiler;
use axle_sema::AnalyzeOptions;

mod common;

#[test]
#[ignore]
fn probe_hir_codegen_on_every_stdlib_axle_file() {
    let (axle_dir, files) = common::stdlib_axle_files();

    for path in files {
        let label = path.strip_prefix(&axle_dir).unwrap_or(&path);
        println!("\n=== {} ===", label.display());
        let text = fs::read_to_string(&path).unwrap();
        let tokens = match axle_lexer::tokenize(&text) {
            Ok(t) => t,
            Err(e) => {
                println!("LEX: {:?}", e);
                continue;
            }
        };
        let program = match axle_parser::parse(tokens) {
            Ok(p) => p,
            Err(e) => {
                println!("PARSE: {:?}", e);
                continue;
            }
        };
        let hir = match axle_sema::analyze_with_opts(&program, AnalyzeOptions::for_user()) {
            Ok(hir) => hir,
            Err(errs) => {
                println!("SEMA: {} error(s)", errs.len());
                continue;
            }
        };
        println!(
            "  fns: {:?}",
            hir.functions
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>(),
        );
        match Compiler::new("probe").compile_hir_to_bitcode(&hir) {
            Ok(bytes) => println!("CODEGEN OK ({} bytes)", bytes.len()),
            Err(errs) => {
                println!("CODEGEN: {} error(s)", errs.len());
                for e in errs.iter().take(5) {
                    println!("  - {:?}", e);
                }
            }
        }
    }
}

//! Probe: which stdlib `.axle` modules successfully lower through
//! the HIR codegen today? Same gate the `build.rs` §5.6 emission
//! phase will use once it's wired. Ignored by default — run with
//!
//!     cargo test -p axle_stdlib --test codegen_probe -- --ignored --nocapture

use std::fs;
use std::path::PathBuf;

#[test]
#[ignore]
fn probe_hir_codegen_on_every_stdlib_axle_file() {
    let axle_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("axle");
    let mut files: Vec<PathBuf> = fs::read_dir(&axle_dir)
        .unwrap()
        .filter_map(|e| {
            let p = e.unwrap().path();
            (p.extension().and_then(|s| s.to_str()) == Some("axle")).then_some(p)
        })
        .collect();
    files.sort();

    for path in files {
        println!("\n=== {} ===", path.file_name().unwrap().to_string_lossy());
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
        let typed = match axle_sema::analyze(&program) {
            Ok(t) => t,
            Err(errs) => {
                println!("SEMA: {} error(s)", errs.len());
                continue;
            }
        };
        let Some(hir) = typed.hir else {
            println!("SEMA: no HIR attached — running build_hir directly to see why");
            match axle_sema::hir_builder::build_hir(&program) {
                Ok(_) => println!("  build_hir returned Ok but analyze didn't attach"),
                Err(errs) => {
                    println!("  build_hir errors: {}", errs.len());
                    for e in errs.iter().take(5) {
                        println!("    - {}", e);
                    }
                }
            }
            continue;
        };
        println!(
            "  fns: {:?}",
            hir.functions.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        );
        match axle_codegen::Compiler::new("probe").compile_hir_to_bitcode(&hir) {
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

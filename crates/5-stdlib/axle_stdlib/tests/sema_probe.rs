//! Probe: run `axle_sema::analyze_with_opts` on every stdlib `.axle` file and
//! print the errors. Ignored by default; run with
//!
//!     cargo test -p axle_stdlib --test sema_probe -- --ignored --nocapture
//!
//! Answers whether a module analyses on its own, outside the build's
//! stdlib-context entry point.

use std::fs;

use axle_sema::AnalyzeOptions;

mod common;

#[test]
#[ignore]
fn probe_sema_on_every_stdlib_axle_file() {
    let (axle_dir, files) = common::stdlib_axle_files();

    for path in files {
        let label = path.strip_prefix(&axle_dir).unwrap_or(&path);
        println!("\n=== {} ===", label.display());
        let text = fs::read_to_string(&path).unwrap();
        let tokens = match axle_lexer::tokenize(&text) {
            Ok(t) => t,
            Err(e) => {
                println!("LEX ERROR: {:?}", e);
                continue;
            }
        };
        let program = match axle_parser::parse(tokens) {
            Ok(p) => p,
            Err(e) => {
                println!("PARSE ERROR: {:?}", e);
                continue;
            }
        };
        match axle_sema::analyze_with_opts(&program, AnalyzeOptions::for_user()) {
            Ok(_) => println!("SEMA OK"),
            Err(errs) => {
                println!("SEMA: {} error(s)", errs.len());
                for e in errs.iter().take(8) {
                    println!("  - {}", e);
                }
            }
        }
    }
}

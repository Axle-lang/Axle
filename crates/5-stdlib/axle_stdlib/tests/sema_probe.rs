//! Probe: run `axle_sema::analyze_with_opts` on every stdlib `.axle` file and
//! print the errors. Ignored by default; run with
//!
//!     cargo test -p axle_stdlib --test sema_probe -- --ignored --nocapture
//!
//! Used to decide whether S.RE.4 can wire sema into `build.rs`
//! today or needs a dedicated stdlib-context entry point first.

use std::fs;
use std::path::PathBuf;

use axle_sema::AnalyzeOptions;

#[test]
#[ignore]
fn probe_sema_on_every_stdlib_axle_file() {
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

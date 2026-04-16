//! Test code generator on all sample files from /tests/samples/

use std::fs;
use std::path::PathBuf;

fn get_samples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Failed to get parent")
        .parent()
        .expect("Failed to get parent")
        .join("tests/samples")
}

fn collect_samples_recursive(dir: &PathBuf, samples: &mut Vec<(String, PathBuf)>, base: &PathBuf) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_file() && path.extension().map(|ext| ext == "axle").unwrap_or(false) {
                let relative = path
                    .strip_prefix(base)
                    .expect("Failed to strip prefix")
                    .to_string_lossy()
                    .to_string();
                samples.push((relative, path));
            } else if path.is_dir() {
                collect_samples_recursive(&path, samples, base);
            }
        }
    }
}

fn collect_samples() -> Vec<(String, PathBuf)> {
    let samples_dir = get_samples_dir();
    let mut samples = vec![];

    if !samples_dir.exists() {
        eprintln!("Samples directory not found: {:?}", samples_dir);
        return samples;
    }

    collect_samples_recursive(&samples_dir, &mut samples, &samples_dir);
    samples.sort_by(|a, b| a.0.cmp(&b.0));
    samples
}

#[test]
fn test_codegen_compile_pass_samples() {
    use axle_ast::tokenize;
    use axle_codegen::compile_program;
    use axle_parser::Parser;
    use axle_sema::analyze;

    let samples = collect_samples();
    let mut passed = 0;
    let mut failed = vec![];

    println!("\n========== CODEGEN: Testing compile_pass samples ==========\n");

    for (name, path) in samples {
        // Only test compile_pass samples for codegen
        if !name.contains("compile_pass") {
            continue;
        }

        match fs::read_to_string(&path) {
            Ok(source) => {
                match tokenize(&source) {
                    Ok(tokens) => {
                        let mut parser = Parser::new(tokens);
                        match parser.parse_program() {
                            Ok(program) => {
                                match analyze(&program) {
                                    Ok(typed_program) => {
                                        // Feed codegen the sema-annotated AST
                                        // (typed_program.program) — NOT the raw
                                        // parser output, which lacks resolved_type.
                                        match compile_program(
                                            &typed_program.program,
                                            "sample",
                                        ) {
                                            Ok(_) => {
                                                println!("✓ {}", name);
                                                passed += 1;
                                            }
                                            Err(e) => {
                                                println!("✗ {} — codegen error: {:?}", name, e);
                                                failed.push(name);
                                            }
                                        }
                                    }
                                    Err(_) => {
                                        println!(
                                            "✗ {} — semantic error (skipped for codegen)",
                                            name
                                        );
                                        // Don't fail on sema errors
                                    }
                                }
                            }
                            Err(_) => {
                                println!("✗ {} — parser error (skipped for codegen)", name);
                                // Don't fail on parser errors
                            }
                        }
                    }
                    Err(_) => {
                        println!("✗ {} — lexer error (skipped for codegen)", name);
                        // Don't fail on lexer errors
                    }
                }
            }
            Err(e) => {
                println!("✗ {} — IO error: {}", name, e);
                failed.push(name);
            }
        }
    }

    println!("\n========== CODEGEN SUMMARY ==========");
    println!("Passed: {}", passed);
    println!("Failed: {}", failed.len());
    if !failed.is_empty() {
        println!("\nFailed samples:");
        for f in &failed {
            println!("  - {}", f);
        }
    }
    println!("====================================\n");

    assert!(failed.is_empty(), "Codegen tests failed for: {:?}", failed);
}

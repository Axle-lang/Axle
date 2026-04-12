//! Integration test that exercises all sample files through the compiler pipeline

use std::fs;
use std::path::PathBuf;

fn get_samples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Failed to get parent directory")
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
fn test_samples_lexer() {
    use axle_ast::tokenize;

    let samples = collect_samples();
    let mut passed = 0;
    let mut failed = vec![];

    for (name, path) in samples {
        // Skip compile_fail samples for lexer tests
        if name.contains("compile_fail") {
            continue;
        }

        match fs::read_to_string(&path) {
            Ok(source) => match tokenize(&source) {
                Ok(_) => {
                    println!("✓ LEXER: {}", name);
                    passed += 1;
                }
                Err(errors) => {
                    println!("✗ LEXER: {} — lexer errors:", name);
                    for error in errors {
                        println!("  {}", error);
                    }
                    failed.push(name);
                }
            },
            Err(e) => {
                println!("✗ LEXER: {} — IO error: {}", name, e);
                failed.push(name);
            }
        }
    }

    println!(
        "\nLexer: {} passed, {} failed",
        passed,
        failed.len()
    );
    assert!(failed.is_empty(), "Failed samples: {:?}", failed);
}

#[test]
fn test_samples_parser() {
    use axle_ast::tokenize;
    use axle_parser::Parser;

    let samples = collect_samples();
    let mut passed = 0;
    let mut failed = vec![];

    for (name, path) in samples {
        // Skip compile_fail samples for parser tests
        if name.contains("compile_fail") {
            continue;
        }

        match fs::read_to_string(&path) {
            Ok(source) => {
                match tokenize(&source) {
                    Ok(tokens) => {
                        let mut parser = Parser::new(tokens);
                        match parser.parse() {
                            Ok(_) => {
                                println!("✓ PARSER: {}", name);
                                passed += 1;
                            }
                            Err(e) => {
                                println!("✗ PARSER: {} — {}", name, e);
                                failed.push(name);
                            }
                        }
                    }
                    Err(errors) => {
                        println!("✗ PARSER: {} — lexer errors:", name);
                        for error in errors {
                            println!("  {}", error);
                        }
                        failed.push(name);
                    }
                }
            }
            Err(e) => {
                println!("✗ PARSER: {} — IO error: {}", name, e);
                failed.push(name);
            }
        }
    }

    println!(
        "\nParser: {} passed, {} failed",
        passed,
        failed.len()
    );
    assert!(failed.is_empty(), "Failed samples: {:?}", failed);
}

#[test]
fn test_samples_count() {
    let samples = collect_samples();
    println!("Total samples found: {}", samples.len());
    assert!(samples.len() > 0, "No samples found!");
}

//! Test lexer on all sample files from /tests/samples/

use std::fs;
use std::path::PathBuf;

fn get_samples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Failed to get parent")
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
fn test_lexer_all_samples() {
    use axle_lexer::tokenize;

    let samples = collect_samples();
    let mut passed = 0;
    let mut failed = vec![];

    println!(
        "\n========== LEXER: Testing {} samples ==========\n",
        samples.len()
    );

    for (name, path) in samples {
        // Skip compile_fail for lexer tests
        if name.contains("compile_fail") {
            continue;
        }

        match fs::read_to_string(&path) {
            Ok(source) => match tokenize(&source) {
                Ok(_tokens) => {
                    println!("✓ {}", name);
                    passed += 1;
                }
                Err(errors) => {
                    println!("✗ {} — {} lexer errors", name, errors.len());
                    for error in errors.iter().take(2) {
                        println!("    {}", error);
                    }
                    failed.push(name);
                }
            },
            Err(e) => {
                println!("✗ {} — IO error: {}", name, e);
                failed.push(name);
            }
        }
    }

    println!("\n========== LEXER SUMMARY ==========");
    println!("Passed: {}", passed);
    println!("Failed: {}", failed.len());
    if !failed.is_empty() {
        println!("\nFailed samples:");
        for f in &failed {
            println!("  - {}", f);
        }
    }
    println!("==================================\n");

    assert!(failed.is_empty(), "Lexer tests failed for: {:?}", failed);
}

#[test]
fn test_lexer_sample_count() {
    let samples = collect_samples();
    println!("\nTotal samples found: {}", samples.len());
    assert!(!samples.is_empty(), "No samples found!");
}

//! Test semantic analyzer on all sample files from /tests/samples/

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
fn test_sema_all_samples() {
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_lexer::tokenize;
    use axle_parser::Parser;
    use axle_sema::{analyze_with_opts, AnalyzeOptions};

    let samples = collect_samples();
    // Load the real stdlib metadata once so samples that `import` a
    // stdlib class (File, AtomicInteger, UnboundedChannel, …) hit
    // the synthesis path in `hir_builder::stdlib_class` and their
    // imported names resolve as types. Without this, the earlier
    // `analyze(...)` call produced an empty stdlib metadata and
    // every stdlib-class annotation surfaced `E0014 Undefined
    // type`.
    let mut stdlib_meta: StdlibMetadata =
        bincode::deserialize(axle_stdlib::STDLIB_METADATA).expect("stdlib_meta.bin must decode");
    // Mirror the CLI's merge so sema tests see the runtime
    // exception roots (`Throwable` / `Exception` / `Error`,
    // defined in `runtime/lang.axle`) — user-declared exception
    // subclasses (`MyError extends Exception { ... }`) need
    // them resolvable at class-declaration time.
    if !axle_runtime::RUNTIME_METADATA.is_empty() {
        if let Ok(runtime) = bincode::deserialize::<StdlibMetadata>(axle_runtime::RUNTIME_METADATA)
        {
            let mut modules = runtime.modules;
            modules.extend(std::mem::take(&mut stdlib_meta.modules));
            stdlib_meta.modules = modules;
        }
    }
    let mut passed = 0;
    let mut failed = vec![];

    println!(
        "\n========== SEMA: Testing {} samples ==========\n",
        samples.len()
    );

    for (name, path) in samples {
        // Skip compile_fail — those are supposed to error.
        if name.contains("compile_fail") {
            continue;
        }
        // Skip the legacy showcase folders (05_types/, 06_oop/,
        // 07_advanced/, 08_modules/, pending_features/). They
        // pre-date the HIR builder and haven't been maintained as
        // the type system evolved — generics, atomic wrappers,
        // nested classes, local imports, etc. The maintained corpus
        // is `tests/samples/compile_pass/`; restrict sema checks to
        // that directory.
        if !name.starts_with("compile_pass") {
            continue;
        }

        match fs::read_to_string(&path) {
            Ok(source) => match tokenize(&source) {
                Ok(tokens) => {
                    let mut parser = Parser::new(tokens);
                    match parser.parse_program() {
                        Ok(program) => match analyze_with_opts(
                            &program,
                            AnalyzeOptions::with_stdlib(&stdlib_meta),
                        ) {
                            Ok(_) => {
                                println!("✓ {}", name);
                                passed += 1;
                            }
                            Err(errors) => {
                                println!("✗ {} — {} semantic errors", name, errors.len());
                                for err in &errors {
                                    println!("    Error: {}", err.message);
                                }
                                failed.push(name);
                            }
                        },
                        Err(e) => {
                            println!("✗ {} — parser error: {}", name, e.message);
                            failed.push(name);
                        }
                    }
                }
                Err(errors) => {
                    println!("✗ {} — {} lexer errors", name, errors.len());
                    failed.push(name);
                }
            },
            Err(e) => {
                println!("✗ {} — IO error: {}", name, e);
                failed.push(name);
            }
        }
    }

    println!("\n========== SEMA SUMMARY ==========");
    println!("Passed: {}", passed);
    println!("Failed: {}", failed.len());
    if !failed.is_empty() {
        println!("\nFailed samples:");
        for f in &failed {
            println!("  - {}", f);
        }
    }
    println!("==================================\n");

    assert!(failed.is_empty(), "Sema tests failed for: {:?}", failed);
}

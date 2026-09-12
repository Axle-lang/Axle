//! Test code generator on all sample files from /tests/samples/

use std::path::PathBuf;
use std::{fs, mem};

fn get_samples_dir() -> PathBuf {
    // A crate lives three deep — `crates/<subsystem>/<crate>` (e.g.
    // `crates/3-codegen/axle_codegen`) — so three `.parent()` hops reach the
    // workspace root before joining `tests/samples`. Two hops land on
    // `crates/`, whose `tests/samples` does not exist: the runner would then
    // find zero samples and pass vacuously.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate dir has a subsystem parent")
        .parent()
        .expect("subsystem dir has a crates parent")
        .parent()
        .expect("crates dir has a workspace-root parent")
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

    // A missing directory means the path resolution is wrong (e.g. the crate
    // depth changed): fail loudly rather than return zero samples and let the
    // suite pass vacuously — an empty CONV-034 corpus certifies nothing.
    assert!(
        samples_dir.exists(),
        "samples directory {samples_dir:?} does not exist — the runner would \
         otherwise test zero samples and pass vacuously (CONV-034)"
    );

    collect_samples_recursive(&samples_dir, &mut samples, &samples_dir);
    samples.sort_by(|a, b| a.0.cmp(&b.0));
    // The corpus is never empty: an empty result means the walk found no
    // `.axle` under an existing directory (a wrong base), which would again
    // certify nothing. Fail rather than pass on zero samples (CONV-034).
    assert!(
        !samples.is_empty(),
        "no `.axle` samples found under {samples_dir:?} — the CONV-034 corpus \
         must not be empty"
    );
    samples
}

#[test]
fn test_codegen_compile_pass_samples() {
    use axle_hir::stdlib_metadata::StdlibMetadata;

    use axle_codegen::Compiler;
    use axle_lexer::tokenize;
    use axle_parser::Parser;
    use axle_sema::{analyze_with_opts, AnalyzeOptions};

    // Mirror the CLI's metadata merge so codegen samples that
    // `use std::xxx::yyy;` see a resolved Function target
    // (instead of the OpaqueImport sentinel codegen rejects).
    let mut stdlib_meta =
        StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA).expect("stdlib_meta.bin must decode");
    if !axle_runtime::RUNTIME_METADATA.is_empty() {
        if let Ok(runtime) = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA) {
            let mut modules = runtime.modules;
            modules.extend(mem::take(&mut stdlib_meta.modules));
            stdlib_meta.modules = modules;
        }
    }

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
                                match analyze_with_opts(
                                    &program,
                                    AnalyzeOptions::with_stdlib(&stdlib_meta),
                                ) {
                                    Ok(hir) => {
                                        match Compiler::new("sample").compile_hir_to_ir_str(&hir) {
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
                                        // A `compile_pass` sample must reach codegen —
                                        // a sema error here is a real failure, not a skip
                                        // (silently skipping let broken samples show green).
                                        println!("✗ {} — semantic error", name);
                                        failed.push(name);
                                    }
                                }
                            }
                            Err(_) => {
                                println!("✗ {} — parser error", name);
                                failed.push(name);
                            }
                        }
                    }
                    Err(_) => {
                        println!("✗ {} — lexer error", name);
                        failed.push(name);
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

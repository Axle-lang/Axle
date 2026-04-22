//! Integration tests for axle CLI pipeline
//! Tests all sample .axle files organized in tests/samples/ directory

use axle_cli::pipeline::run_check_pipeline;
use std::fs;
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is crates/axle_cli, go up two levels to workspace root
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Recursively collect all .axle files from a directory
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

// ========== DYNAMIC SAMPLE SCANNER ==========
// Tests all .axle files in tests/samples/ by scanning at runtime

#[test]
fn compile_pass_samples_pass_full_pipeline() {
    let samples_dir = workspace_root().join("tests/samples/compile_pass");

    let mut failures = vec![];
    let mut success_count = 0;

    if !samples_dir.exists() {
        panic!("compile_pass directory not found at: {:?}", samples_dir);
    }

    let files = collect_axle_files(&samples_dir);

    for path in files {
        let relative = path.strip_prefix(&samples_dir).unwrap();
        let name = relative.to_string_lossy().to_string();
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("IO error reading {}: {}", name, e));

        if run_check_pipeline(&source, &name).is_ok() {
            success_count += 1;
            println!("✓ {}", name);
        } else {
            failures.push(name.clone());
            println!("✗ {}", name);
        }
    }

    println!("\n========== COMPILE_PASS RESULTS ==========");
    println!("Passed: {}", success_count);
    if !failures.is_empty() {
        println!("Failed: {:?}", failures);
    }

    assert!(
        failures.is_empty(),
        "Pipeline failed for {} compile_pass samples: {:?}",
        failures.len(),
        failures
    );
}

#[test]
fn compile_fail_samples_fail_as_expected() {
    let samples_dir = workspace_root().join("tests/samples/compile_fail");

    let mut failures = vec![];
    let mut success_count = 0;

    if !samples_dir.exists() {
        panic!("compile_fail directory not found at: {:?}", samples_dir);
    }

    let files = collect_axle_files(&samples_dir);

    for path in files {
        let relative = path.strip_prefix(&samples_dir).unwrap();
        let name = relative.to_string_lossy().to_string();
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("IO error reading {}: {}", name, e));

        // For compile_fail samples, we expect them to FAIL
        if run_check_pipeline(&source, &name).is_err() {
            success_count += 1;
            println!("✓ {} (correctly failed)", name);
        } else {
            failures.push(name.clone());
            println!("✗ {} (should have failed)", name);
        }
    }

    println!("\n========== COMPILE_FAIL RESULTS ==========");
    println!("Correctly failed: {}", success_count);
    if !failures.is_empty() {
        println!("Incorrectly passed: {:?}", failures);
    }

    assert!(
        failures.is_empty(),
        "compile_fail samples should have failed but passed: {:?}",
        failures
    );
}

// ========== COMPILE_PASS TESTS ==========

#[test]
fn compile_pass_variables() {
    let path = workspace_root().join("tests/compile_pass/variables.axle");
    if !path.exists() {
        println!("Skipping compile_pass/variables.axle (file not found)");
        return;
    }
    let source = fs::read_to_string(&path).expect("Cannot read variables.axle");
    assert!(
        run_check_pipeline(&source, "variables.axle").is_ok(),
        "compile_pass/variables.axle should pass"
    );
}

// ========== COMPILE_FAIL TESTS ==========

#[test]
fn compile_fail_type_mismatch() {
    let path = workspace_root().join("tests/compile_fail/type_mismatch.axle");
    if !path.exists() {
        println!("Skipping compile_fail/type_mismatch.axle (file not found)");
        return;
    }
    let source = fs::read_to_string(&path).expect("Cannot read type_mismatch.axle");
    assert!(
        run_check_pipeline(&source, "type_mismatch.axle").is_err(),
        "compile_fail/type_mismatch.axle should fail"
    );
}

// ========== STDLIB IMPORT TESTS ==========

#[test]
fn stdlib_import_file() {
    let source = r#"
import { File } from "std/io";

void main() {
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_import_file.axle").is_ok(),
        "stdlib File import should pass semantic analysis"
    );
}

#[test]
fn stdlib_import_atomic_integer() {
    let source = r#"
import { AtomicInteger } from "std/concurrent";

void main() {
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_import_atomic.axle").is_ok(),
        "stdlib AtomicInteger import should pass semantic analysis"
    );
}

// ========== CONCURRENCY END-TO-END ==========

/// Compile and execute the spawn/await sample; assert the exit
/// code is 42. This exercises the full pipeline: sema-level
/// `Future<T>` resolution, codegen's thunk + `axle_spawn_i64` /
/// `axle_await_i64` lowering, and the runtime's thread pool
/// dispatch.
#[test]
#[cfg(target_os = "windows")]
fn spawn_await_basic_runs_and_returns_42() {
    use axle_cli::pipeline::compile_to_binary;
    use std::process::Command;

    let sample = workspace_root().join("tests/samples/compile_pass/concurrency/spawn_await_basic.axle");
    let source = fs::read_to_string(&sample).expect("sample must exist");

    let out_dir = std::env::temp_dir().join("axle_spawn_await_smoke");
    let _ = fs::create_dir_all(&out_dir);
    let exe = out_dir.join("spawn_await_smoke.exe");

    let source_path = sample.to_string_lossy().to_string();
    let out_str = exe.to_string_lossy().to_string();
    compile_to_binary(&source, &source_path, &out_str).expect("compile_to_binary failed");

    let status = Command::new(&exe).status().expect("failed to spawn child");
    // The sample's `main` returns `i32 42` and the binary's exit
    // code echoes it — proof that the runtime's spawn/await
    // round-trip moved the `42` from the worker thread back to
    // the caller.
    assert_eq!(status.code(), Some(42));
    let _ = fs::remove_file(&exe);
}

#[test]
fn stdlib_multiple_imports() {
    let source = r#"
import { File } from "std/io";
import { HttpClient } from "std/net";
import { AtomicInteger } from "std/concurrent";

void helper() {
}

void main() {
    helper();
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_multiple_imports.axle").is_ok(),
        "multiple stdlib imports should pass semantic analysis"
    );
}

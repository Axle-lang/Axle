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

/// Extract the optional `// EXPECTED_EXIT: N` header from an Axle
/// source. Samples that set this opt into the build+run pass —
/// the test harness compiles them to an executable, runs it, and
/// asserts the exit code matches.
fn expected_exit_code(source: &str) -> Option<i32> {
    for line in source.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("// EXPECTED_EXIT:") {
            return rest.trim().parse::<i32>().ok();
        }
        if !(trimmed.is_empty() || trimmed.starts_with("//")) {
            break;
        }
    }
    None
}

/// Compile `source` to an executable in a per-sample temp dir and
/// return the resulting path. Windows-only — the linker path
/// embedded in the codegen assumes an MSVC toolchain. Serialised
/// by `BUILD_LOCK` because `axle_codegen::Compiler` + the in-proc
/// LLD driver share per-process state that corrupts under parallel
/// cargo test workers.
#[cfg(target_os = "windows")]
fn compile_sample_to_exe(name: &str, source: &str, source_path: &str) -> std::path::PathBuf {
    use axle_cli::pipeline::compile_to_binary;
    let _guard = BUILD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let stem = std::path::Path::new(name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(['/', '\\'], "_");
    let out_dir = std::env::temp_dir()
        .join("axle_samples_exec")
        .join(&stem);
    let _ = fs::create_dir_all(&out_dir);
    let exe = out_dir.join(format!("{}.exe", stem));
    let out_str = exe.to_string_lossy().to_string();
    compile_to_binary(source, source_path, &out_str)
        .unwrap_or_else(|_| panic!("compile_to_binary failed for {}", name));
    exe
}

/// Process-wide lock for build+run tests.
#[cfg(target_os = "windows")]
static BUILD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Scan `tests/samples/compile_pass/` for samples declaring
/// `// EXPECTED_EXIT: N`. For each, compile + execute + assert the
/// exit code. Keeps end-to-end runtime coverage test-file-driven so
/// new runtime features ship as `.axle` samples rather than extra
/// Rust tests. Windows-only — see `compile_sample_to_exe`.
#[test]
#[cfg(target_os = "windows")]
fn compile_pass_samples_with_expected_exit_run_correctly() {
    use std::process::Command;

    let samples_dir = workspace_root().join("tests/samples/compile_pass");
    let files = collect_axle_files(&samples_dir);

    let mut checked = 0;
    let mut failures: Vec<String> = Vec::new();

    for path in files {
        let relative = path.strip_prefix(&samples_dir).unwrap();
        let name = relative.to_string_lossy().to_string();
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("IO error reading {}: {}", name, e));
        let Some(expected) = expected_exit_code(&source) else {
            continue;
        };
        let exe = compile_sample_to_exe(&name, &source, &path.to_string_lossy());
        let status = Command::new(&exe)
            .status()
            .unwrap_or_else(|e| panic!("failed to run {}: {}", exe.display(), e));
        let actual = status.code();
        if actual == Some(expected) {
            checked += 1;
            println!("✓ {} (exit {})", name, expected);
        } else {
            failures.push(format!(
                "{}: expected exit {}, got {:?}",
                name, expected, actual
            ));
        }
        let _ = fs::remove_file(&exe);
    }

    println!("\n========== EXPECTED_EXIT RESULTS ==========");
    println!("Checked: {}", checked);
    if !failures.is_empty() {
        println!("Failed: {:#?}", failures);
    }
    assert!(
        failures.is_empty(),
        "{} sample(s) with EXPECTED_EXIT failed: {:#?}",
        failures.len(),
        failures
    );
}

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

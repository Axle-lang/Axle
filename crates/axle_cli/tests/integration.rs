//! Integration tests for axle CLI pipeline
//! Tests all lexer samples and integration test fixtures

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

// ========== DYNAMIC SAMPLE SCANNER ==========
// Tests all .nx files in tests/lexer_samples/ by scanning at runtime

#[test]
fn all_lexer_samples_pass_full_pipeline() {
    let samples_dir = workspace_root().join("tests/lexer_samples");

    let mut failures = vec![];
    let mut success_count = 0;

    if !samples_dir.exists() {
        panic!("lexer_samples directory not found at: {:?}", samples_dir);
    }

    let mut files: Vec<_> = fs::read_dir(&samples_dir)
        .expect("cannot read lexer_samples dir")
        .filter_map(|e| {
            let e = e.ok()?;
            let p = e.path();
            if p.extension().map(|x| x == "nx").unwrap_or(false) {
                Some(p)
            } else {
                None
            }
        })
        .collect();

    files.sort();

    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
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

    println!("\n========== RESULTS ==========");
    println!("Passed: {}/25", success_count);
    if !failures.is_empty() {
        println!("Failed: {:?}", failures);
    }

    assert!(
        failures.is_empty(),
        "Pipeline failed for {} samples: {:?}",
        failures.len(),
        failures
    );
}

// ========== INDIVIDUAL SAMPLE TESTS ==========
// Per-sample macro tests for granular CI output

macro_rules! sample_test {
    ($test_name:ident, $filename:literal) => {
        #[test]
        fn $test_name() {
            let path = workspace_root().join("tests/lexer_samples").join($filename);
            assert!(path.exists(), "Sample file not found: {}", $filename);
            let source =
                fs::read_to_string(&path).unwrap_or_else(|_| panic!("Cannot read {}", $filename));
            assert!(
                run_check_pipeline(&source, $filename).is_ok(),
                "Pipeline failed for {}",
                $filename
            );
        }
    };
}

// All 25 sample tests
sample_test!(sample_01_hello, "01_hello.nx");
sample_test!(sample_02_variables, "02_variables.nx");
sample_test!(sample_03_arithmetic, "03_arithmetic.nx");
sample_test!(sample_04_control_flow, "04_control_flow.nx");
sample_test!(sample_05_for_loop, "05_for_loop.nx");
sample_test!(sample_06_function_types, "06_function_types.nx");
sample_test!(sample_07_struct, "07_struct.nx");
sample_test!(sample_08_class, "08_class.nx");
sample_test!(sample_09_arrays, "09_arrays.nx");
sample_test!(sample_10_strings, "10_strings.nx");
sample_test!(sample_11_numbers, "11_numbers.nx");
sample_test!(sample_12_characters, "12_characters.nx");
sample_test!(sample_13_booleans, "13_booleans.nx");
sample_test!(sample_14_operators, "14_operators.nx");
sample_test!(sample_15_bitwise, "15_bitwise.nx");
sample_test!(sample_16_exceptions, "16_exceptions.nx");
sample_test!(sample_17_memory, "17_memory.nx");
sample_test!(sample_18_concurrency, "18_concurrency.nx");
sample_test!(sample_19_imports, "19_imports.nx");
sample_test!(sample_20_generics, "20_generics.nx");
sample_test!(sample_21_match, "21_match.nx");
sample_test!(sample_22_enums, "22_enums.nx");
sample_test!(sample_23_interfaces, "23_interfaces.nx");
sample_test!(sample_24_annotations, "24_annotations.nx");
sample_test!(sample_25_complex, "25_complex.nx");

// ========== COMPILE_PASS TESTS ==========

#[test]
fn compile_pass_variables() {
    let path = workspace_root().join("tests/compile_pass/variables.nx");
    if !path.exists() {
        println!("Skipping compile_pass/variables.nx (file not found)");
        return;
    }
    let source = fs::read_to_string(&path).expect("Cannot read variables.nx");
    assert!(
        run_check_pipeline(&source, "variables.nx").is_ok(),
        "compile_pass/variables.nx should pass"
    );
}

// ========== COMPILE_FAIL TESTS ==========

#[test]
fn compile_fail_type_mismatch() {
    let path = workspace_root().join("tests/compile_fail/type_mismatch.nx");
    if !path.exists() {
        println!("Skipping compile_fail/type_mismatch.nx (file not found)");
        return;
    }
    let source = fs::read_to_string(&path).expect("Cannot read type_mismatch.nx");
    assert!(
        run_check_pipeline(&source, "type_mismatch.nx").is_err(),
        "compile_fail/type_mismatch.nx should fail"
    );
}

// ========== STDLIB IMPORT TESTS ==========

#[test]
fn stdlib_import_file() {
    let source = r#"
import { File } from "std/io";

function main(): void {
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_import_file.nx").is_ok(),
        "stdlib File import should pass semantic analysis"
    );
}

#[test]
fn stdlib_import_atomic_integer() {
    let source = r#"
import { AtomicInteger } from "std/concurrent";

function main(): void {
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_import_atomic.nx").is_ok(),
        "stdlib AtomicInteger import should pass semantic analysis"
    );
}

#[test]
fn stdlib_multiple_imports() {
    let source = r#"
import { File } from "std/io";
import { HttpClient } from "std/net";
import { AtomicInteger } from "std/concurrent";

function helper(): void {
}

function main(): void {
    helper();
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_multiple_imports.nx").is_ok(),
        "multiple stdlib imports should pass semantic analysis"
    );
}

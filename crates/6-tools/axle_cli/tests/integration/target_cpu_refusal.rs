//! `axle build --target-cpu <feature>` through the real executable: a CPU
//! *feature* given where a processor belongs ends in an ordinary diagnostic and
//! a failing exit code, never in an abort of the process from inside LLVM.
//!
//! The abort is what makes the test meaningful: without the refusal the child
//! dies with `LLVM ERROR: 64-bit code requested on a subtarget that doesn't
//! support it!`, a message and an exit status no Axle diagnostic produces. Both
//! optimisation tiers are held, because below `-O2` no machine is built from the
//! name and LLVM meets it only as a function attribute.

use std::fs;
use std::process::{Command, Output};

use crate::support::workspace_root;

/// A program that compiles; only the flag under test can make the build fail.
const PROGRAM: &str = "fn main() : i32 { return 0; }\n";

/// What LLVM prints when it aborts on the name.
const LLVM_ABORT_MARK: &str = "LLVM ERROR";

/// Build [`PROGRAM`] with `--target-cpu=<cpu>` at `-O<level>`.
fn build_with_cpu(cpu: &str, level: u8, tag: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("axle_target_cpu_{}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch directory");
    let source = dir.join(format!("{tag}.axle"));
    let binary = dir.join(format!("{tag}.out"));
    fs::write(&source, PROGRAM).expect("write the program");

    let output = Command::new(env!("CARGO_BIN_EXE_axle"))
        .current_dir(workspace_root())
        .arg("build")
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .arg(format!("-O{level}"))
        .arg(format!("--target-cpu={cpu}"))
        .output()
        .expect("run axle build");
    let _ = fs::remove_file(&source);
    let _ = fs::remove_file(&binary);
    output
}

/// The refusal text carries the way out, and nothing came from LLVM's abort.
fn assert_refused_as_a_feature(out: &Output) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{out:?}");

    assert!(!stderr.contains(LLVM_ABORT_MARK), "{stderr}");
    assert!(stderr.contains("CPU feature"), "{stderr}");
    assert!(stderr.contains("--target-features"), "{stderr}");
}

#[test]
fn test_target_cpu_feature_name_is_refused_at_the_default_level() {
    assert_refused_as_a_feature(&build_with_cpu("avx512", 1, "bare_o1"));
}

#[test]
fn test_target_cpu_feature_name_is_refused_when_the_optimiser_builds_a_machine() {
    assert_refused_as_a_feature(&build_with_cpu("avx512", 2, "bare_o2"));
}

#[test]
fn test_target_cpu_signed_feature_name_is_refused() {
    assert_refused_as_a_feature(&build_with_cpu("+avx512", 2, "signed_o2"));
}

#[test]
fn test_target_cpu_empty_value_is_refused_with_a_message() {
    let out = build_with_cpu("", 1, "empty");
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(!stderr.contains(LLVM_ABORT_MARK), "{stderr}");
    assert!(stderr.contains("the value is empty"), "{stderr}");
}

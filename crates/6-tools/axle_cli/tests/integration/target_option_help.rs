//! The target options through the real executable: each lists what it takes
//! when given `help`, and a `--target-features` entry LLVM would only warn about
//! ends in a diagnostic that offers the spelling the user meant.
//!
//! The warning is what makes the refusal meaningful: without it LLVM prints
//! `'+avx512' is not a recognized feature for this target (ignoring feature)`
//! and builds the program without the instructions the user asked for.

use std::fs;
use std::process::{Command, Output};

use crate::support::workspace_root;

/// A program that compiles; only the flag under test can make the build fail.
const PROGRAM: &str = "fn main() : i32 { return 0; }\n";

/// What LLVM prints for a feature it does not know.
const LLVM_WARNING_MARK: &str = "not a recognized feature";

/// The triple the listings are asked for, so the answers do not depend on the
/// machine running the test.
const LINUX_X86: &str = "x86_64-unknown-linux-gnu";

/// Run `axle build` over [`PROGRAM`] with `flags`.
fn build_with(flags: &[&str], tag: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("axle_target_help_{}", std::process::id()));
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
        .args(flags)
        .output()
        .expect("run axle build");
    let _ = fs::remove_file(&source);
    let _ = fs::remove_file(&binary);
    output
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A refusal that comes from the compiler's own check, not from LLVM.
fn assert_refused(out: &Output) -> String {
    let stderr = stderr_of(out);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(!stderr.contains(LLVM_WARNING_MARK), "{stderr}");
    assert!(!stderr.contains("LLVM ERROR"), "{stderr}");
    stderr
}

#[test]
fn test_target_cpu_help_lists_the_processors_and_builds_nothing() {
    let out = build_with(&["--target", LINUX_X86, "--target-cpu", "help"], "cpu_help");
    let stdout = stdout_of(&out);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    for name in ["x86-64-v3", "x86-64-v4", "skylake", "znver3", "native"] {
        assert!(stdout.contains(name), "{name}\n{stdout}");
    }
    assert!(stdout.contains("--target-features"), "{stdout}");
}

#[test]
fn test_target_cpu_help_lists_the_processors_of_the_target_asked_for() {
    let out = build_with(
        &[
            "--target",
            "aarch64-unknown-linux-gnu",
            "--target-cpu",
            "help",
        ],
        "cpu_help_arm",
    );
    let stdout = stdout_of(&out);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(stdout.contains("aarch64-unknown-linux-gnu"), "{stdout}");
    assert!(!stdout.contains("skylake"), "{stdout}");
}

#[test]
fn test_target_features_help_lists_each_feature_with_its_description() {
    let out = build_with(
        &["--target", LINUX_X86, "--target-features", "help"],
        "features_help",
    );
    let stdout = stdout_of(&out);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    for name in ["avx2", "avx512f", "fma", "sse4.2"] {
        assert!(stdout.contains(name), "{name}\n{stdout}");
    }
    assert!(stdout.contains("+name"), "{stdout}");
}

#[test]
fn test_target_help_lists_the_supported_triples() {
    let out = build_with(&["--target", "help"], "target_help");
    let stdout = stdout_of(&out);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(stdout.contains(LINUX_X86), "{stdout}");
    assert!(stdout.contains("(the host)"), "{stdout}");
}

#[test]
fn test_target_features_family_name_is_refused_with_its_members() {
    let out = build_with(&["--target-features", "+avx512"], "family");
    let stderr = assert_refused(&out);

    assert!(stderr.contains("`+avx512`"), "{stderr}");
    assert!(stderr.contains("`+avx512f`"), "{stderr}");
    assert!(stderr.contains("--target-features help"), "{stderr}");
}

#[test]
fn test_target_features_misspelling_is_refused_with_the_nearest_feature() {
    let out = build_with(&["--target-features", "+avx22"], "typo");
    let stderr = assert_refused(&out);

    assert!(stderr.contains("Did you mean `+avx2`?"), "{stderr}");
}

#[test]
fn test_target_features_missing_sign_is_refused_with_the_fix() {
    let out = build_with(&["--target-features", "avx2"], "unsigned");
    let stderr = assert_refused(&out);

    assert!(stderr.contains("Did you mean `+avx2`?"), "{stderr}");
}

#[test]
fn test_target_features_entry_after_a_good_one_is_the_one_named() {
    let out = build_with(&["--target-features", "+avx2,+avx512"], "second");
    let stderr = assert_refused(&out);

    assert!(stderr.contains("entry `+avx512`"), "{stderr}");
}

#[test]
fn test_target_features_valid_list_builds_without_a_warning() {
    let out = build_with(&["--target-features", "+avx2,+fma"], "valid");

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!stderr_of(&out).contains(LLVM_WARNING_MARK), "{out:?}");
}

#[test]
fn test_target_features_refusal_holds_below_the_optimiser_tier() {
    let out = build_with(&["-O0", "--target-features", "+avx512"], "o0");

    assert_refused(&out);
}

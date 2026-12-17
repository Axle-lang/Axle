//! The target options through the real executable: each lists what it takes
//! when given `help`, and a `--target-features` entry LLVM would only warn about
//! ends in a diagnostic that offers the spelling the user meant.
//!
//! The warning is what makes the refusal meaningful: without it LLVM prints
//! `'+avx512' is not a recognized feature for this target (ignoring feature)`
//! and builds the program without the instructions the user asked for.

use crate::cli_build::{
    assert_refused, build_source, build_with, stderr_of, stdout_of, LLVM_WARNING_MARK,
};

/// The triple every test below names, so the answers do not depend on the
/// machine running the test: an x86 backend is always linked, and a
/// `--target-features` entry is judged against the target, not the host. The
/// refusal comes before the target's archives are looked for, so the host needs
/// none of them.
const LINUX_X86: &str = "x86_64-unknown-linux-gnu";

/// A program with enough functions for the codegen-unit planner to give each of
/// four units some of them.
const SEVERAL_FUNCTIONS: &str = "fn a() : i32 { return 1; }\n\
    fn b() : i32 { return 2; }\n\
    fn c() : i32 { return 3; }\n\
    fn d() : i32 { return 4; }\n\
    fn main() : i32 { return a() + b() + c() + d() - 10; }\n";

/// Emit IR only: the refusal and the acceptance both happen before any link,
/// which a cross target would otherwise need a linker for.
const EMIT_IR: &str = "--emit=llvm";

#[test]
fn test_target_cpu_help_lists_the_processors_and_builds_nothing() {
    let out = build_with(&["--target", LINUX_X86, "--target-cpu", "help"], "cpu_help");
    let stdout = stdout_of(&out);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    for name in ["x86-64-v3", "x86-64-v4", "skylake", "znver3"] {
        assert!(stdout.contains(name), "{name}\n{stdout}");
    }
    assert!(stdout.contains("--target-features"), "{stdout}");
}

#[test]
fn test_target_cpu_help_offers_native_for_the_host_target() {
    let out = build_with(&["--target-cpu", "help"], "cpu_help_host");
    let stdout = stdout_of(&out);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(stdout.contains("native"), "{stdout}");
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
    let out = build_with(
        &["--target", LINUX_X86, "--target-features", "+avx512"],
        "family",
    );
    let stderr = assert_refused(&out);

    assert!(stderr.contains("`+avx512`"), "{stderr}");
    assert!(stderr.contains("`+avx512f`"), "{stderr}");
    assert!(stderr.contains("--target-features help"), "{stderr}");
}

#[test]
fn test_target_features_misspelling_is_refused_with_the_nearest_feature() {
    let out = build_with(
        &["--target", LINUX_X86, "--target-features", "+avx22"],
        "typo",
    );
    let stderr = assert_refused(&out);

    assert!(stderr.contains("Did you mean `+avx2`?"), "{stderr}");
}

#[test]
fn test_target_features_missing_sign_is_refused_with_the_fix() {
    let out = build_with(
        &["--target", LINUX_X86, "--target-features", "avx2"],
        "unsigned",
    );
    let stderr = assert_refused(&out);

    assert!(stderr.contains("Did you mean `+avx2`?"), "{stderr}");
}

#[test]
fn test_target_features_entry_after_a_good_one_is_the_one_named() {
    let out = build_with(
        &["--target", LINUX_X86, "--target-features", "+avx2,+avx512"],
        "second",
    );
    let stderr = assert_refused(&out);

    assert!(stderr.contains("entry `+avx512`"), "{stderr}");
}

#[test]
fn test_target_features_valid_list_builds_without_a_warning() {
    let out = build_with(
        &[
            "--target",
            LINUX_X86,
            EMIT_IR,
            "--target-features",
            "+avx2,+fma",
        ],
        "valid",
    );

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!stderr_of(&out).contains(LLVM_WARNING_MARK), "{out:?}");
}

#[test]
fn test_target_features_refusal_holds_below_the_optimiser_tier() {
    let out = build_with(
        &["--target", LINUX_X86, "-O0", "--target-features", "+avx512"],
        "o0",
    );

    assert_refused(&out);
}

#[test]
fn test_target_features_value_led_by_a_minus_is_taken_as_the_value() {
    let out = build_with(
        &["--target", LINUX_X86, EMIT_IR, "--target-features", "-avx2"],
        "minus_led",
    );

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!stderr_of(&out).contains(LLVM_WARNING_MARK), "{out:?}");
}

#[test]
fn test_target_features_capitalised_name_is_refused_with_its_lowercase_spelling() {
    let out = build_with(
        &["--target", LINUX_X86, EMIT_IR, "--target-features=+AVX2"],
        "capitalised",
    );
    let stderr = assert_refused(&out);

    assert!(stderr.contains("entry `+AVX2`"), "{stderr}");
    assert!(stderr.contains("Did you mean `+avx2`?"), "{stderr}");
}

#[test]
fn test_target_features_space_after_a_comma_is_refused_as_whitespace_not_as_a_sign() {
    let out = build_with(
        &[
            "--target",
            LINUX_X86,
            EMIT_IR,
            "--target-features=+avx2, +fma",
        ],
        "padded",
    );
    let stderr = assert_refused(&out);

    assert!(stderr.contains("whitespace"), "{stderr}");
    assert!(!stderr.contains("Did you mean"), "{stderr}");
}

#[test]
fn test_target_features_several_codegen_units_report_one_refusal() {
    let out = build_source(
        SEVERAL_FUNCTIONS,
        &["--target-features", "+avx512", "--codegen-units", "4"],
        "units",
    );
    let stderr = assert_refused(&out);

    assert_eq!(
        stderr.matches("invalid --target-features").count(),
        1,
        "{stderr}"
    );
}

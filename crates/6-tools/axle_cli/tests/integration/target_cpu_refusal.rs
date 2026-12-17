//! `axle build --target-cpu <feature>` through the real executable: a CPU
//! *feature* given where a processor belongs ends in an ordinary diagnostic and
//! a failing exit code, never in an abort of the process from inside LLVM.
//!
//! The abort is what makes the test meaningful: without the refusal the child
//! dies with `LLVM ERROR: 64-bit code requested on a subtarget that doesn't
//! support it!`, a message and an exit status no Axle diagnostic produces. Both
//! optimisation tiers are held, because below `-O2` no machine is built from the
//! name and LLVM meets it only as a function attribute.

use std::process::Output;

use crate::cli_build::{assert_refused, build_with};

/// Build the shared program with `--target-cpu=<cpu>` at `-O<level>`.
fn build_with_cpu(cpu: &str, level: u8, tag: &str) -> Output {
    let optimisation = format!("-O{level}");
    let target_cpu = format!("--target-cpu={cpu}");
    build_with(&[optimisation.as_str(), target_cpu.as_str()], tag)
}

/// The refusal text carries the way out, and nothing came from LLVM's abort.
fn assert_refused_as_a_feature(out: &Output) {
    let stderr = assert_refused(out);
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
    let stderr = assert_refused(&out);

    assert!(stderr.contains("the value is empty"), "{stderr}");
}

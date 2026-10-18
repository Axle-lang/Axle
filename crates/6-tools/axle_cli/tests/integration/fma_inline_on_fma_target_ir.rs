//! The vector `fma` lowers inline when the compiled target has FMA, and keeps
//! the runtime-dispatched kernel when it does not.
//!
//! A target with FMA executes `llvm.fma` as one instruction, so routing it
//! through a trampoline (three spills, an indirect call, a reload) only adds
//! cost. A target without FMA cannot name the instruction, so a capable CPU can
//! only reach it through the kernel the runtime picks at startup. Both answers
//! round once; the run test pins that on the build that takes each path.
//!
//! Naming the CPU keeps the capabilities sema and codegen read the same on
//! every build machine.

use std::fs;

use axle_cli::pipeline::PipelineOptions;
use axle_codegen::OptLevel;

use super::run::{run_under_watchdog, RunOutcome, RUN_TIMEOUT};
use super::support::{
    compile_sample_to_exe_with, emit_ir_raw_for_cpu, normalize_exit_code, workspace_root,
};

const DISPATCHED: &str = "tests/samples/compile_pass/simd/splat_fma_sum.axle";
const WITNESS: &str = "tests/samples/compile_pass/simd/fma_single_rounding_witness.axle";

/// The CPU name that gives the target FMA on every build machine.
const FMA_CPU: &str = "x86-64-v3";

fn ir_for(cpu: Option<&str>) -> String {
    emit_ir_raw_for_cpu(&workspace_root().join(DISPATCHED), OptLevel::O2, cpu)
        .expect("the sample must compile")
}

#[test]
fn test_fma_on_a_target_with_fma_lowers_to_the_inline_intrinsic() {
    let ir = ir_for(Some(FMA_CPU));
    assert!(
        ir.contains("@llvm.fma.v4f64(<4 x double>"),
        "a target with FMA must inline the intrinsic:\n{ir}"
    );
    assert!(
        !ir.contains("__axle_simd_fma_"),
        "no trampoline is wanted where the target already fuses:\n{ir}"
    );
}

/// The control that keeps the test above from passing on a build that never
/// dispatched at all. The default x86-64 target has no FMA.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_fma_on_the_default_x86_target_keeps_the_runtime_kernel() {
    let ir = ir_for(None);
    assert!(
        ir.contains("call void @__axle_simd_fma_f64x4"),
        "the default x86-64 target has no FMA and must keep the kernel:\n{ir}"
    );
}

fn run_witness(name: &str, cpu: Option<&str>) -> Option<i32> {
    let path = workspace_root().join(WITNESS);
    let source = fs::read_to_string(&path).expect("read the witness");
    let exe = compile_sample_to_exe_with(
        name,
        &source,
        &path.to_string_lossy(),
        PipelineOptions {
            target_cpu: cpu.map(str::to_string),
            ..PipelineOptions::default()
        },
    );
    match run_under_watchdog(exe.path(), RUN_TIMEOUT) {
        RunOutcome::Exited { code, .. } => normalize_exit_code(code),
        RunOutcome::TimedOut => panic!("the fma witness did not terminate"),
    }
}

#[test]
fn test_fma_rounds_once_on_the_default_build() {
    assert_eq!(run_witness("fma_witness_default", None), Some(0));
}

/// Runs only where the host can execute the build, which is what a target with
/// FMA needs; elsewhere the instruction would fault, not fail the assertion.
#[test]
fn test_fma_rounds_once_on_a_build_that_inlines_it() {
    let host = axle_codegen::host_simd_capabilities();
    if !(host.has_avx2 && host.has_fma) {
        return;
    }
    assert_eq!(run_witness("fma_witness_inline", Some(FMA_CPU)), Some(0));
}

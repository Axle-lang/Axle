//! IR-shape guard: the lane width sema plans is the emitted target's, not the
//! machine compiling.
//!
//! A default build stamps `x86-64-v2` (128-bit SSE4.2) on every function but
//! the `x86-64-v3` copies multiversioning appends, so a `<16 x i32>` or
//! `<8 x i32>` in any other function is a width the target cannot execute and
//! LLVM must split back into narrow operations; the copies are planned for 256
//! bits on purpose and are left out of that question. The raw module is read
//! because the widths in question are the ones sema chose, before LLVM's own
//! vectoriser has had a say. Both directions are asked, so the guard cannot
//! pass on a host of either width: the default must stay at four lanes and an
//! explicit `x86-64-v3` must reach eight.

use axle_codegen::OptLevel;

use super::simd_multiversion_ir::original_definitions;
use super::support::{emit_ir_raw_for_cpu, function_body, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/simd/auto_vectorize_lanes_follow_target.axle";

fn module_for(cpu: Option<&str>) -> String {
    emit_ir_raw_for_cpu(&workspace_root().join(SAMPLE), OptLevel::O2, cpu)
        .expect("the sample must compile")
}

fn main_body(cpu: Option<&str>) -> String {
    function_body(&module_for(cpu), "main").to_string()
}

/// The text of every function a host below v3 runs: `main` and the hot loops
/// moved out of it, but not the `x86-64-v3` copies, which are compiled for the
/// upgraded level and plan its width.
fn original_bodies() -> String {
    original_definitions(&module_for(None)).join("\n")
}

#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_lanes_default_build_plans_only_baseline_width() {
    let body = original_bodies();

    assert!(
        body.contains("<4 x i32>"),
        "the originals must vectorise at 128 bits — without it this guard asks nothing:\n{body}"
    );

    for wide in ["<8 x i32>", "<16 x i32>"] {
        assert!(
            !body.contains(wide),
            "`{wide}` in a default build: sema planned lanes for the compiling machine, \
             not for the `x86-64-v2` target:\n{body}"
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_lanes_x86_64_v3_plans_avx2_width() {
    let body = main_body(Some("x86-64-v3"));

    assert!(
        body.contains("<8 x i32>"),
        "`--target-cpu x86-64-v3` must reach 256-bit lanes:\n{body}"
    );
    assert!(
        !body.contains("<16 x i32>"),
        "x86-64-v3 has no AVX-512, so no 512-bit lanes:\n{body}"
    );
}

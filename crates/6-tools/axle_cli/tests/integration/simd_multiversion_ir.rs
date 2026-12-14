//! A default x86-64 build carries an `x86-64-v3` copy of each 256-bit vector
//! function, entered on a v3 host, an `x86-64-v4` copy of each function that
//! holds a 512-bit vector, entered on an AVX-512 host, and every body answers
//! the same.
//!
//! The IR half reads the emitted module: the copy is defined beside the
//! original, compiled for its level, its `fma` inline, while the original keeps
//! the runtime kernel. A build that names v3 itself carries no copy: the control
//! that keeps the first assertions from passing on a module that copies
//! everything. The run half executes the binary under the host's level and two
//! caps below it and holds every run to the sample's exit code.

use std::fs;

use axle_cli::pipeline::PipelineOptions;
use axle_codegen::OptLevel;

use super::run::{run_under_watchdog_with_env, RunOutcome, RUN_TIMEOUT};
use super::support::{
    compile_sample_to_exe_with, emit_ir_raw_for_cpu, normalize_exit_code, workspace_root,
};

const SAMPLE: &str = "tests/samples/compile_pass/simd/multiversion_copy_agrees.axle";

/// A large function whose hot loops move out and take the copy.
const OUTLINED_LOOP: &str =
    "tests/samples/compile_pass/simd/multiversion_outlined_loop_agrees.axle";

/// A method's copy over its receiver, and the `while` loop of a throwing body
/// moved out; capped, the portable `fma` kernels answer instead.
const METHOD_AND_LOOP: &str =
    "tests/samples/compile_pass/simd/multiversion_method_and_throwing_loop_agree.axle";

/// The entry and an inner copy, run on both bodies.
const ENTRY_AND_INNER: &str =
    "tests/samples/compile_pass/simd/multiversion_entry_and_inner_copies.axle";

/// A throwing function whose hot loop reads two outer `f32x8` splats: the loop
/// moves out with them declared again, and takes the copy.
const REMATERIALISED_SPLAT: &str =
    "tests/samples/compile_pass/simd/multiversion_rematerialised_splat_agrees.axle";

/// A function holding a `u32x16`, whose inner copy a 512-bit signature needs,
/// and one holding an `f32x8` and an exact `fma`: the v3 and v4 copies, and
/// the three levels' bodies answering alike.
const V4_TIER: &str = "tests/samples/compile_pass/simd/multiversion_v4_tier_agrees.axle";

/// A copy that calls a scalar callee which is itself no copy: the callee's
/// arithmetic is inlined into a body compiled with an FMA unit.
const INLINED_CALLEE: &str =
    "tests/samples/compile_pass/simd/multiversion_inlined_callee_agrees.axle";

/// The suffix an `x86-64-v3` copy's name carries (`naming::x86_v3_copy`).
pub(crate) const COPY_SUFFIX: &str = "$v3";

/// The suffix an `x86-64-v4` copy's name carries (`naming::x86_v4_copy`).
pub(crate) const V4_COPY_SUFFIX: &str = "$v4";

/// The `target-cpu` a v3 copy is compiled for.
const V3_CPU_ATTR: &str = "\"target-cpu\"=\"x86-64-v3\"";

/// The `target-cpu` a v4 copy is compiled for.
const V4_CPU_ATTR: &str = "\"target-cpu\"=\"x86-64-v4\"";

/// The ordinal of `x86-64-v3` on the scale `AXLE_SIMD_LEVEL` caps: below v4,
/// so an AVX-512 host runs the v3 copies.
const BELOW_V4: &str = "2";

/// The ordinal of `x86-64-v2` on the scale `AXLE_SIMD_LEVEL` caps: below v3,
/// so a v3 host runs the original bodies.
const BELOW_V3: &str = "1";

fn ir_for(cpu: Option<&str>) -> String {
    emit_ir_raw_for_cpu(&workspace_root().join(SAMPLE), OptLevel::O2, cpu)
        .expect("the sample must compile")
}

/// The text of the definition whose name contains `name`, up to its closing
/// brace.
pub(crate) fn definition<'a>(ir: &'a str, name: &str) -> Option<&'a str> {
    let start = ir
        .match_indices("define ")
        .map(|(at, _)| at)
        .find(|at| ir[*at..].lines().next().is_some_and(|l| l.contains(name)))?;
    let end = ir[start..].find("\n}").map(|len| start + len)?;
    Some(&ir[start..end])
}

/// Whether a `define` line names a copy, of either level.
pub(crate) fn is_copy_header(header: &str) -> bool {
    [COPY_SUFFIX, V4_COPY_SUFFIX].iter().any(|suffix| {
        header.contains(&format!("{suffix}(")) || header.contains(&format!("{suffix}\"("))
    })
}

/// The attribute group `definition`'s header names, the line that carries the
/// `target-cpu` the function is compiled for.
fn attribute_group<'a>(ir: &'a str, definition: &str) -> Option<&'a str> {
    let header = definition.lines().next()?;
    let tag = header.rsplit_once(" #")?.1;
    let id: String = tag.chars().take_while(char::is_ascii_digit).collect();
    let marker = format!("attributes #{id} = ");
    ir.lines().find(|line| line.starts_with(&marker))
}

/// Every definition of `ir` that is not a copy of either level, header
/// included: the bodies a host below v3 runs, which the build's own target
/// governs.
pub(crate) fn original_definitions(ir: &str) -> Vec<&str> {
    ir.match_indices("define ")
        .filter_map(|(start, _)| {
            let rest = &ir[start..];
            let header = rest.lines().next()?;
            let end = rest.find("\n}")?;
            (!is_copy_header(header)).then_some(&rest[..end])
        })
        .collect()
}

#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_multiversion_default_build_defines_a_v3_copy_with_inline_fma() {
    let ir = ir_for(None);
    let copy_name = format!("residue{COPY_SUFFIX}");
    let copy = definition(&ir, &copy_name).unwrap_or_else(|| panic!("no copy:\n{ir}"));

    assert!(
        copy.contains("@llvm.fma.v4f64("),
        "the copy has FMA and must inline it:\n{copy}"
    );
    assert!(
        !copy.contains("__axle_simd_fma_"),
        "the copy must not call the runtime kernel:\n{copy}"
    );
    assert!(
        ir.contains(V3_CPU_ATTR),
        "the copy must be compiled for x86-64-v3:\n{ir}"
    );

    let original = definition(&ir, "residue(")
        .or_else(|| definition(&ir, "residue\""))
        .unwrap_or_else(|| panic!("no original:\n{ir}"));

    assert!(
        original.contains("__axle_simd_cpu_level"),
        "the original must open on the switch:\n{original}"
    );
    assert!(
        original.contains("call void @__axle_simd_fma_f64x4"),
        "the original keeps the build's kernel:\n{original}"
    );
}

#[test]
fn test_simd_multiversion_build_already_at_v3_carries_no_copy() {
    let ir = ir_for(Some("x86-64-v3"));

    assert!(
        !ir.contains(COPY_SUFFIX),
        "a build at v3 has nothing to switch to:\n{ir}"
    );
    assert!(!ir.contains("__axle_simd_cpu_level"), "{ir}");
}

/// The loop that reads the outer splats moves out and is copied: the copy holds
/// the inline `fma`, and the vectors never cross the call, so the moved loop's
/// original opens on the switch like any entry.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_multiversion_loop_over_outer_splats_moves_out_and_takes_the_copy() {
    let ir = emit_ir_raw_for_cpu(
        &workspace_root().join(REMATERIALISED_SPLAT),
        OptLevel::O2,
        None,
    )
    .expect("the sample must compile");
    let copy_name = format!("fused_rows$loop0{COPY_SUFFIX}");
    let copy = definition(&ir, &copy_name).unwrap_or_else(|| panic!("no copy:\n{ir}"));

    assert!(
        copy.contains("@llvm.fma.v8f32("),
        "the copy has FMA and must inline it:\n{copy}"
    );

    let original = definition(&ir, "fused_rows$loop0(")
        .or_else(|| definition(&ir, "fused_rows$loop0\""))
        .unwrap_or_else(|| panic!("no moved loop:\n{ir}"));

    assert!(
        original.contains("__axle_simd_cpu_level"),
        "the moved loop must open on the switch:\n{original}"
    );
}

/// A build with copies gives up the licence to fuse in every function: an
/// instruction that carries it would be fused by the copy's FMA unit once its
/// function is inlined there, and the original, which rounds twice, would
/// answer otherwise. The build at v3 has its own FMA unit, no copy, and keeps
/// the licence: the control that keeps the first assertion from passing on a
/// module that never carried one.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_multiversion_a_build_with_copies_carries_no_fusing_licence() {
    let path = workspace_root().join(INLINED_CALLEE);
    let with_copies =
        emit_ir_raw_for_cpu(&path, OptLevel::O2, None).expect("the sample must compile");
    let at_v3 = emit_ir_raw_for_cpu(&path, OptLevel::O2, Some("x86-64-v3"))
        .expect("the sample must compile");

    assert!(
        definition(&with_copies, &format!("scale_and_mad{COPY_SUFFIX}")).is_some(),
        "the sample must carry a copy:\n{with_copies}"
    );
    for line in with_copies
        .lines()
        .filter(|l| l.contains("fmul") || l.contains("fadd"))
    {
        assert!(
            !line.contains(" contract "),
            "a fusing licence survived: {line}"
        );
    }
    assert!(
        at_v3
            .lines()
            .any(|l| l.contains("fmul contract") || l.contains("fadd contract")),
        "a build with its own FMA keeps the licence:\n{at_v3}"
    );
}

fn run_sample(sample: &str, name: &str, envs: &[(&str, &str)]) -> Option<i32> {
    let path = workspace_root().join(sample);
    let source = fs::read_to_string(&path).expect("read the sample");
    let exe = compile_sample_to_exe_with(
        name,
        &source,
        &path.to_string_lossy(),
        PipelineOptions::default(),
    );
    match run_under_watchdog_with_env(exe.path(), RUN_TIMEOUT, envs) {
        RunOutcome::Exited { code, .. } => normalize_exit_code(code),
        RunOutcome::TimedOut => panic!("the multiversion sample did not terminate"),
    }
}

/// The first run takes the highest copies the host allows, the second is held
/// below v4 (an AVX-512 host takes the v3 copies) and the third below v3 (the
/// build-level bodies); on an older host the runs coincide. Whatever the host,
/// each level's body must pass.
#[test]
fn test_simd_multiversion_both_bodies_answer_the_sample() {
    for (sample, stem) in [
        (SAMPLE, "multiversion"),
        (ENTRY_AND_INNER, "multiversion_entry"),
        (OUTLINED_LOOP, "multiversion_outlined"),
        (METHOD_AND_LOOP, "multiversion_method"),
        (REMATERIALISED_SPLAT, "multiversion_remat"),
        (V4_TIER, "multiversion_v4_tier"),
        (INLINED_CALLEE, "multiversion_inlined_callee"),
    ] {
        let levels: [(&str, &[(&str, &str)]); 3] = [
            ("host_level", &[]),
            (
                "below_v4",
                &[(axle_common::abi::runtime_env::SIMD_LEVEL_ENV, BELOW_V4)],
            ),
            (
                "below_v3",
                &[(axle_common::abi::runtime_env::SIMD_LEVEL_ENV, BELOW_V3)],
            ),
        ];
        for (level, envs) in levels {
            let name = format!("{stem}_{level}");
            assert_eq!(run_sample(sample, &name, envs), Some(0), "{sample} {level}");
        }
    }
}

/// A function holding a `u32x16` is copied for both levels: the v4 copy is
/// compiled for `x86-64-v4` and the v3 copy for `x86-64-v3`, each attribute
/// group read off its own definition, and the original opens on the CPU-level
/// byte. The `f32x8` function has a v3 copy and no v4 one, so the binary grows
/// only where 512-bit registers exist.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_multiversion_avx512_function_has_a_v4_copy_compiled_for_x86_64_v4() {
    let ir = emit_ir_raw_for_cpu(&workspace_root().join(V4_TIER), OptLevel::O2, None)
        .expect("the sample must compile");
    let v4 = definition(&ir, &format!("add_rounds{V4_COPY_SUFFIX}"))
        .unwrap_or_else(|| panic!("no v4 copy:\n{ir}"));
    let v4_group = attribute_group(&ir, v4).unwrap_or_else(|| panic!("no attributes:\n{v4}"));

    assert!(v4_group.contains(V4_CPU_ATTR), "{v4_group}");

    let v3 = definition(&ir, &format!("add_rounds{COPY_SUFFIX}"))
        .unwrap_or_else(|| panic!("no v3 copy:\n{ir}"));
    let v3_group = attribute_group(&ir, v3).unwrap_or_else(|| panic!("no attributes:\n{v3}"));

    assert!(v3_group.contains(V3_CPU_ATTR), "{v3_group}");

    let original = definition(&ir, "add_rounds(")
        .or_else(|| definition(&ir, "add_rounds\""))
        .unwrap_or_else(|| panic!("no original:\n{ir}"));

    assert!(
        original.contains("__axle_simd_cpu_level"),
        "the original must open on the switch:\n{original}"
    );
    assert!(
        definition(&ir, &format!("fused{COPY_SUFFIX}")).is_some(),
        "the fma function has a v3 copy:\n{ir}"
    );
    assert!(
        definition(&ir, &format!("fused{V4_COPY_SUFFIX}")).is_none(),
        "a 256-bit body has nothing to gain from v4:\n{ir}"
    );
}

/// The v4 test sits ahead of the v3 one in the original's head, and a 512-bit
/// signature's inner copies are never opened by a switch.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_multiversion_original_tests_v4_before_v3_and_a_wide_signature_has_no_switch() {
    let ir = emit_ir_raw_for_cpu(&workspace_root().join(V4_TIER), OptLevel::O2, None)
        .expect("the sample must compile");
    let original = definition(&ir, "add_rounds(")
        .or_else(|| definition(&ir, "add_rounds\""))
        .unwrap_or_else(|| panic!("no original:\n{ir}"));

    let call_to = |suffix: &str| original.find(&format!("add_rounds{suffix}"));
    let (v4_call, v3_call) = (call_to(V4_COPY_SUFFIX), call_to(COPY_SUFFIX));

    assert!(
        v4_call.is_some() && v4_call < v3_call,
        "the v4 call must come first:\n{original}"
    );

    let step = definition(&ir, "step(")
        .or_else(|| definition(&ir, "step\""))
        .unwrap_or_else(|| panic!("no original step:\n{ir}"));
    assert!(
        !step.contains("__axle_simd_cpu_level"),
        "a wide signature must not be opened by a switch:\n{step}"
    );
}

/// A build already at v3 has no v4 copy to switch to: the control that keeps
/// the two assertions above from passing on a module that copies everything.
#[test]
fn test_simd_multiversion_build_already_at_v3_carries_no_v4_copy() {
    let ir = emit_ir_raw_for_cpu(
        &workspace_root().join(V4_TIER),
        OptLevel::O2,
        Some("x86-64-v3"),
    )
    .expect("the sample must compile");

    assert!(!ir.contains(V4_COPY_SUFFIX), "{ir}");
    assert!(!ir.contains(COPY_SUFFIX), "{ir}");
}

/// The entry is copied and opens on the switch; a function with an `f32x8`
/// signature gets an inner copy that no switch opens, so its original body
/// never reads the CPU-level byte.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_multiversion_copies_the_entry_and_keeps_wide_signatures_inner() {
    let ir = emit_ir_raw_for_cpu(&workspace_root().join(ENTRY_AND_INNER), OptLevel::O2, None)
        .expect("the sample must compile");
    let main_copy = format!("main{COPY_SUFFIX}");
    assert!(
        definition(&ir, &main_copy).is_some(),
        "no copy of main:\n{ir}"
    );

    let square_copy = format!("square{COPY_SUFFIX}");
    assert!(
        definition(&ir, &square_copy).is_some(),
        "no inner copy:\n{ir}"
    );

    let square = definition(&ir, "square(")
        .or_else(|| definition(&ir, "square\""))
        .unwrap_or_else(|| panic!("no original square:\n{ir}"));

    assert!(
        !square.contains("__axle_simd_cpu_level"),
        "a wide signature must not be opened by a switch:\n{square}"
    );
}

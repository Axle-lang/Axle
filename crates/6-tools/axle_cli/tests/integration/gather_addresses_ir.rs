//! A literal vector list whose lanes are raw reads is a gather over their
//! addresses: the `x86-64-v3` copy of the function reads it through
//! `llvm.masked.gather` over eight pointers, the build's own body through an
//! unaligned load and an `insertelement` per lane, and neither calls the reader.
//!
//! The module is read as Axle emits it, before LLVM's passes: the question is
//! which form codegen chose for each body, and an optimiser that scalarises a
//! gather the baseline cannot run would blur it.

use axle_codegen::OptLevel;

use super::simd_multiversion_ir::{definition, COPY_SUFFIX};
use super::support::{emit_ir_raw_for_cpu, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/simd/gather_addresses_agrees.axle";

/// The function of the sample that builds the `u32x8` from eight raw reads.
const GATHERING_FUNCTION: &str = "gathered_weighted_raw";

/// The function every lane called before the list became a gather.
const READER: &str = "readWord";

/// The gather intrinsic over eight 32-bit lanes.
const GATHER_INTRINSIC: &str = "@llvm.masked.gather.v8i32.v8p0";

fn ir() -> String {
    emit_ir_raw_for_cpu(&workspace_root().join(SAMPLE), OptLevel::O2, None)
        .expect("the sample must compile")
}

#[cfg(target_arch = "x86_64")]
#[test]
fn test_gather_addresses_v3_copy_reads_the_lanes_through_one_masked_gather() {
    let ir = ir();
    let copy_name = format!("{GATHERING_FUNCTION}{COPY_SUFFIX}");
    let copy = definition(&ir, &copy_name).unwrap_or_else(|| panic!("no copy:\n{ir}"));

    assert!(
        copy.contains(GATHER_INTRINSIC),
        "the copy has a gather instruction and must use it:\n{copy}"
    );
    assert!(
        !copy.contains(READER),
        "the lanes are read in place, not through the reader:\n{copy}"
    );
}

#[cfg(target_arch = "x86_64")]
#[test]
fn test_gather_addresses_build_body_reads_each_lane_and_inserts_it() {
    let ir = ir();
    let original = definition(&ir, &format!("{GATHERING_FUNCTION}("))
        .or_else(|| definition(&ir, &format!("{GATHERING_FUNCTION}\"")))
        .unwrap_or_else(|| panic!("no original:\n{ir}"));

    assert!(
        !original.contains("llvm.masked.gather"),
        "the portable level has no gather instruction:\n{original}"
    );
    assert!(
        original.contains("insertelement"),
        "the build's body inserts each lane it read:\n{original}"
    );
    assert!(
        !original.contains(READER),
        "the lanes are read in place, not through the reader:\n{original}"
    );
}

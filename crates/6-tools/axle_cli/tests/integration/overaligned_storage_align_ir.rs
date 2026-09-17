//! IR-text guard for the alignment an access to a SIMD lane claims when the lane
//! lives in allocated storage.
//!
//! An `f64x4` asks for 32-byte alignment and no allocation tier provides it:
//! `malloc`, the arena bump, and the payload after a `Shared` or array header
//! are 16-aligned (`limits::ALLOCATION_ALIGN`). A load, a store or a pointer
//! attribute claiming 32 lets LLVM pick an aligned move, which faults on that
//! storage from `-O2` on. One sample per tier, because each reaches the claim
//! through a different door: a field GEP on an object, an element GEP on a
//! buffer, a frame parameter's `align` attribute.
//!
//! The runs of the same samples are the other half, and not a sufficient one:
//! whether an aligned move over a `Shared` payload faults depends on the block
//! the cache hands back. The claim itself is what this reads.
//!
//! Read at `-O1`, before LLVM's optimisation pipeline has inferred alignment of
//! its own.

use std::collections::HashSet;

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const SAMPLES: &[&str] = &[
    "tests/samples/compile_pass/simd/overaligned_lane_field_on_heap_objects.axle",
    "tests/samples/compile_pass/simd/overaligned_lane_field_on_arena_objects.axle",
    "tests/samples/compile_pass/simd/overaligned_lane_field_on_shared_objects.axle",
    "tests/samples/compile_pass/simd/overaligned_lane_elements_in_dynamic_array.axle",
    "tests/samples/compile_pass/simd/overaligned_lane_local_across_await.axle",
];

/// Lines of `ir` claiming more alignment than any allocation provides.
///
/// A stack slot and a global are exempt, and so is an access through a slot —
/// including one a stack-slot split carved out of a larger one: those really
/// are aligned to their type, so their `align 32` is a fact, not a claim.
fn overclaims(ir: &str) -> Vec<&str> {
    let slots: HashSet<&str> = ir
        .lines()
        .filter_map(|l| l.trim().split_once(" = alloca "))
        .map(|(name, _)| name)
        .collect();
    let through_a_slot = |line: &str| line.split([',', ' ']).any(|token| slots.contains(token));
    ir.lines()
        .map(str::trim)
        .filter(|l| !l.contains(" = alloca ") && !l.starts_with('@'))
        .filter(|l| !through_a_slot(l))
        .filter(|l| {
            l.split([',', ' '])
                .collect::<Vec<_>>()
                .windows(2)
                .any(|w| w[0] == "align" && w[1].parse::<u64>().is_ok_and(|n| n > 16))
        })
        .collect()
}

#[test]
fn test_lane_in_allocated_storage_claims_no_more_than_the_allocation_alignment() {
    for sample in SAMPLES {
        let ir = emit_ir(&workspace_root().join(sample), OptLevel::O1)
            .expect("O1 emit of an over-aligned lane sample");
        assert!(
            ir.contains("<4 x double>"),
            "{sample} must emit lane accesses, or this guards nothing:\n{ir}"
        );
        let claims = overclaims(&ir);
        assert!(
            claims.is_empty(),
            "{sample}: an access through allocated storage claims more than the \
             16-byte alignment every tier provides, and an aligned move over it \
             faults:\n{}",
            claims.join("\n")
        );
    }
}

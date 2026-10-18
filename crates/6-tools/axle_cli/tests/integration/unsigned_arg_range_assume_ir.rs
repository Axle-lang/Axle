//! IR-text guard for the range assumed about a call argument.
//!
//! Sema proves an interval as mathematical integers; codegen states it as a
//! compare at the argument's width. Reading a `u8` bound signed turns `255` into
//! `-1`, and `assume(slot <= -1)` is false for every byte below 128 — LLVM then
//! deletes the path. The sample passes a `u8` proven `[0, 255]` to a callee that
//! indexes with it, so whatever is stated must be stated unsigned.
//!
//! Read from the module **as codegen emitted it**.

use super::support::raw_ir;

const SAMPLE: &str =
    "tests/samples/compile_pass/types/unsigned_argument_range_is_assumed_unsigned.axle";

#[test]
fn test_unsigned_byte_argument_range_is_never_compared_signed() {
    let ir = raw_ir(SAMPLE);
    let signed_byte_compares: Vec<&str> = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.contains("icmp sle i8") || l.contains("icmp sge i8"))
        .collect();
    assert!(
        signed_byte_compares.is_empty(),
        "a `u8` bound is compared unsigned; signed reads `255` as `-1`:\n  {}",
        signed_byte_compares.join("\n  ")
    );
    assert!(
        !ir.contains("@llvm.assume(i1 false)"),
        "an assumed-false condition deletes the path it dominates:\n{ir}"
    );
}

//! IR-text guard: a 32-bit division by a constant reaches LLVM as a plain
//! `sdiv` / `srem` where LLVM expands it, and as codegen's own sequence below.
//!
//! The assertion reads codegen's module before the pipeline runs, so it asks
//! what was emitted rather than what survived: a 128-bit product on a 32-bit
//! operand is the table's 64-bit magic paid in full at a width that needs less.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/narrow_constant_division.axle";

/// The type of the product the 64-bit magic table takes the high half of.
const WIDE_PRODUCT: &str = "i128";

/// True when an instruction line (not the `datalayout` header) names the wide product.
fn has_wide_product(ir: &str) -> bool {
    ir.lines()
        .filter(|line| line.starts_with("  "))
        .any(|line| line.contains(WIDE_PRODUCT))
}

#[test]
fn test_narrow_constant_division_o2_leaves_the_expansion_to_llvm() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O2).expect("O2 emit");
    assert!(
        !has_wide_product(&ir),
        "a 32-bit division by a constant must not carry a 128-bit product:\n{ir}"
    );
    assert!(
        ir.contains("sdiv i32") && ir.contains("srem i32"),
        "the plain division is what LLVM expands:\n{ir}"
    );
}

#[test]
fn test_narrow_constant_division_o1_keeps_the_codegen_sequence() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("O1 emit");
    assert!(
        has_wide_product(&ir),
        "below -O2 nothing else strength-reduces the division:\n{ir}"
    );
}

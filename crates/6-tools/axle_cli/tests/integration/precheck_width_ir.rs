//! IR-text guard: a precheck over 32-bit operands forms its span in 64 bits.
//!
//! Sema stamps the width from the operands (`HirBoundsPrecheck::width`); a
//! span of `i32` values with small strides cannot pass `2^63`, and 128-bit
//! arithmetic survives LLVM's pipeline as two registers per value. The check
//! reads the precheck's own labels, so a function with no precheck at all
//! cannot pass it.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/arrays/loop_hoist_exact_index.axle";

#[test]
fn test_precheck_over_i32_operands_forms_its_span_in_64_bits() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O1).expect("O1 emit of the cursor sample");
    let spans: Vec<&str> = ir
        .lines()
        .filter(|l| l.contains("%idx.span.max") && l.contains(" = add "))
        .collect();
    assert!(
        !spans.is_empty(),
        "the sample must carry a hoisted precheck, or there is no width to check:\n{ir}"
    );
    for line in spans {
        assert!(
            line.contains(" i64 ") && !line.contains("i128"),
            "a span over i32 operands is formed in i64: {line}"
        );
    }
}

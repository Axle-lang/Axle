//! IR-text guard: a copy loop whose range sema cannot prove becomes one
//! `memcpy`, with the check that stands for the loop's guards emitted before
//! it.
//!
//! The growth step of a byte buffer — a fresh array, the live prefix copied,
//! the array published — copies `self.length` elements, a count no analysis
//! bounds. The loop guarded each index; the copy checks the range once against
//! both lengths. A `memcpy` with no check before it would be a copy past a
//! buffer on the input the loop stopped at.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/arrays/array_copy_into_fresh_grown.axle";

#[test]
fn test_unproven_copy_is_a_memcpy_behind_its_range_check() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O1).expect("O1 emit of the growth sample");
    let body: Vec<&str> = ir
        .lines()
        .skip_while(|l| !(l.starts_with("define") && l.contains("grow(")))
        .take_while(|l| !l.starts_with('}'))
        .collect();
    let copy = body
        .iter()
        .position(|l| l.contains("call void @llvm.memcpy"))
        .unwrap_or_else(|| {
            panic!(
                "the growth copy must lower to a memcpy:\n{}",
                body.join("\n")
            )
        });
    let check = body
        .iter()
        .position(|l| l.contains("bulk.shorter"))
        .unwrap_or_else(|| panic!("the copy must carry its range check:\n{}", body.join("\n")));
    assert!(
        check < copy,
        "the range check runs before the copy:\n{}",
        body.join("\n")
    );
    assert!(
        body.iter()
            .any(|l| l.contains(&format!("@{}", symbol::PANIC_OOB))),
        "the check stops the program the way the loop's guard did"
    );
}

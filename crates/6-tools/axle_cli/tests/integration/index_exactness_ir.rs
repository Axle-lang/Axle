//! IR-text guard: the root of a covered index carries exactly the overflow
//! flags its operands' signs justify, and nothing outside a covered index does.
//!
//! The precheck proves the formed value lies in `[0, 2^31)`. With a literal
//! `≥ 0` added, a signed overflow would have wrapped below zero, so `source + 1`
//! is `nsw` — which is what lets LLVM widen it to `sext(source) + 1` and see the
//! three reads of one cursor as one address plus constants — but not `nuw`,
//! since the cursor's sign is unknown. The cursor's own step is outside the
//! proof — after the last iteration it forms a value no access reads — so it
//! must stay a wrapping `add`; flagging it would make its overflow poison.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/arrays/loop_hoist_exact_index.axle";
const SIGNS: &str = "tests/samples/compile_pass/arrays/loop_hoist_index_operand_signs.axle";

/// The `op` instructions on `i32` in the named function, but the loop latch's
/// own step — the induction's increment, which the range engine flags and
/// which is not what these tests are about.
fn index_ops<'a>(ir: &'a str, function: &str, op: &str) -> Vec<&'a str> {
    let opcode = format!(" = {op} ");
    ir.lines()
        .skip_while(|l| !(l.starts_with("define") && l.contains(&format!("@{function}("))))
        .take_while(|l| !l.starts_with('}'))
        .filter(|l| l.contains(&opcode) && l.contains(" i32 "))
        .filter(|l| !l.trim_start().starts_with("%loop.i.inc"))
        .collect()
}

/// The instructions of `ops` carrying an overflow flag.
fn flagged<'a>(ops: &[&'a str]) -> Vec<&'a str> {
    ops.iter()
        .copied()
        .filter(|l| l.contains("nsw") || l.contains("nuw"))
        .collect()
}

#[test]
fn test_covered_index_is_exact_and_the_cursor_step_wraps() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O1).expect("O1 emit of the cursor sample");
    let adds = index_ops(&ir, "sum", "add");
    let step: Vec<&&str> = adds
        .iter()
        .filter(|l| l.trim_end().ends_with(", 3"))
        .collect();
    assert_eq!(
        step.len(),
        1,
        "the cursor step `source + 3` must be emitted once, or the assertions \
         below read the wrong instruction:\n{}",
        adds.join("\n")
    );
    assert!(
        !step[0].contains("nsw") && !step[0].contains("nuw"),
        "the cursor step is outside the precheck's proof and must wrap: {}",
        step[0]
    );
    for offset in [", 1", ", 2"] {
        let formed: Vec<&&str> = adds
            .iter()
            .filter(|l| l.trim_end().ends_with(offset))
            .collect();
        assert!(
            !formed.is_empty()
                && formed
                    .iter()
                    .all(|l| l.contains("add nsw ") && !l.contains("nuw")),
            "`source{offset}` indexes a covered read and must carry `nsw` alone:\n{}",
            adds.join("\n")
        );
    }
}

/// An offset of unknown sign beside an induction `≥ 0` is `nsw` and never
/// `nuw` — `i + (-1)` is `i + 0xFFFF_FFFF` unsigned. An induction plus a
/// literal, both `≥ 0`, is exact both ways. In `(i + big) + big + 2` only the
/// root, whose literal is `≥ 0`, is `nsw`; the inner sums overflow on the way
/// to an in-range index and must wrap. The loops' accumulations carry no claim.
#[test]
fn test_covered_index_flags_follow_the_operands_signs() {
    let sample = workspace_root().join(SIGNS);
    let ir = emit_ir_raw(&sample, OptLevel::O1).expect("O1 emit of the signs sample");

    let window = index_ops(&ir, "window", "add");
    let window_flagged = flagged(&window);
    assert!(
        window_flagged.len() == 1
            && window_flagged[0].contains("add nsw ")
            && !window_flagged[0].contains("nuw"),
        "exactly `i + d` must carry a flag, and it must be `nsw` alone:\n{}",
        window.join("\n")
    );

    let shifted = index_ops(&ir, "shifted", "add");
    let shifted_flagged = flagged(&shifted);
    assert!(
        shifted_flagged.len() == 1 && shifted_flagged[0].contains("add nuw nsw"),
        "exactly `i + 1` must carry a flag, and it must be `nuw nsw`:\n{}",
        shifted.join("\n")
    );

    let wrapped = index_ops(&ir, "wrapped", "add");
    let wrapped_flagged = flagged(&wrapped);
    assert!(
        wrapped_flagged.len() == 1
            && wrapped_flagged[0].contains("add nsw ")
            && !wrapped_flagged[0].contains("nuw")
            && wrapped_flagged[0].trim_end().ends_with(", 2"),
        "only the root `+ 2` may carry a flag, `nsw` alone:\n{}",
        wrapped.join("\n")
    );
}

/// `i - 1` over an induction `≥ 0`: the result is `≥ 0`, so `i ≥ 1` and the
/// difference is exact both ways. `(n - 1) - i` subtracts from a value whose
/// sign nothing proves: a wrapped difference can land in range, so no flag.
#[test]
fn test_covered_index_subtraction_flags_follow_the_left_operand() {
    let sample = workspace_root().join(SIGNS);
    let ir = emit_ir_raw(&sample, OptLevel::O1).expect("O1 emit of the signs sample");
    let backward = index_ops(&ir, "backward", "sub");
    assert!(
        backward.len() == 1 && backward[0].contains("sub nuw nsw"),
        "`i - 1` over a non-negative induction must be `nuw nsw`:\n{}",
        backward.join("\n")
    );
    let mirrored = index_ops(&ir, "mirrored", "sub");
    assert!(
        !mirrored.is_empty() && flagged(&mirrored).is_empty(),
        "a difference from a value of unknown sign must wrap:\n{}",
        mirrored.join("\n")
    );
}

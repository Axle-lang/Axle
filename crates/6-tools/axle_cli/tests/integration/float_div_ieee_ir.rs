//! IR-text guard for float division following IEEE-754: `float_division_ieee.axle`
//! divides by a run-time zero, and `main`'s body must hold the bare `fdiv` /
//! `frem` with no zero-divisor compare, panic call or abort edge around it.
//!
//! Read at O0, where no LLVM pass can fold or drop a branch: a guard that codegen
//! emitted would still be in the text. The reading is restricted to `main`, the
//! only function the sample defines, so whatever else the emitted module carries
//! cannot decide the assertion. The sample also exits non-zero when a division
//! aborts or returns a finite value, which is the behavioural half of the same
//! claim.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{function_body, ir_at};

const SAMPLE: &str = "tests/samples/compile_pass/operators/float_division_ieee.axle";

/// Block-name prefixes of the zero-divisor guards a division can carry: the float
/// one this sample is about, and the integer and vector ones that must not appear
/// either, since the sample divides no integer.
const GUARD_LABEL_PREFIXES: [&str; 4] = ["fdiv.guard", "sdiv.guard", "udiv.guard", "vdiv.guard"];

#[test]
fn test_float_division_emits_no_zero_divisor_guard() {
    let ir = ir_at(SAMPLE, OptLevel::O0);
    let body = function_body(&ir, "main");
    for label in GUARD_LABEL_PREFIXES {
        assert!(
            !body.contains(label),
            "a float `/` or `%` is IEEE-754 and must not be guarded: `{label}` in main:\n{body}"
        );
    }
    assert!(
        !body.contains(symbol::PANIC_MSG),
        "no division of this sample may call the panic entry point:\n{body}"
    );
}

/// The fast-math flags LLVM prints between an opcode and its operand type.
const FAST_MATH_FLAGS: [&str; 8] = [
    "fast", "nnan", "ninf", "nsz", "arcp", "contract", "afn", "reassoc",
];

/// `operands` with the leading fast-math flags removed, so the text starts at the
/// operand type whatever `FpMode` stamped on the instruction.
fn without_fast_math_flags(operands: &str) -> &str {
    let mut rest = operands;
    while let Some(word) = rest.split_whitespace().next() {
        if !FAST_MATH_FLAGS.contains(&word) {
            break;
        }
        rest = rest[word.len()..].trim_start();
    }
    rest
}

/// How many `opcode` instructions over `operand_type` (`float`, `double`,
/// `<4 x double>`) `body` holds, regardless of the fast-math flags between the
/// opcode and the type.
fn count_instructions(body: &str, opcode: &str, operand_type: &str) -> usize {
    let opcode_marker = format!("= {opcode} ");
    let type_marker = format!("{operand_type} ");
    body.lines()
        .filter_map(|line| line.split_once(&opcode_marker))
        .map(|(_, operands)| without_fast_math_flags(operands))
        .filter(|operands| operands.starts_with(&type_marker))
        .count()
}

#[test]
fn test_float_division_emits_the_bare_division_and_remainder() {
    let ir = ir_at(SAMPLE, OptLevel::O0);
    let body = function_body(&ir, "main");
    let expected = [
        ("fdiv", "double"),
        ("frem", "double"),
        ("fdiv", "float"),
        ("frem", "float"),
        ("fdiv", "<4 x double>"),
        ("frem", "<4 x double>"),
    ];
    // Without the instruction the no-guard assertions would pass on a body that
    // lost the division.
    for (opcode, operand_type) in expected {
        assert!(
            count_instructions(body, opcode, operand_type) > 0,
            "the sample divides at run time: a `{opcode} {operand_type}` must survive in main:\n{body}"
        );
    }
}

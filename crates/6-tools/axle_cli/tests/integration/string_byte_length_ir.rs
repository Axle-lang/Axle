//! IR-text guard: `string.byteLength` costs no call.
//!
//! It is a built-in *property*, next to `length`, and the two lower through
//! different machinery on purpose. `length` counts codepoints — a scan the
//! runtime owns, so it resolves to a stdlib function and the module carries a
//! call to it. `byteLength` is already in the string's header, so it routes to
//! the compiler builtin `axle_codegen`'s dispatcher lowers as a negative GEP
//! plus a `load i64`; routing it through a stdlib function instead would pay a
//! call to read a field.
//!
//! The assertion is the contrast, on one module that reads both: no call for
//! the byte length, and a real call for the codepoint count. The second half is
//! what keeps the first from being vacuous — a sample where neither length was
//! read would satisfy "no byte-length call" without having tested anything.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// Reads `length` and `byteLength` on the same text, and asserts on the
/// difference between them.
const SAMPLE: &str = "tests/samples/compile_pass/strings/byte_length_bounds_a_byte_walk.axle";

/// The codepoint count's callee — `string.length` resolves to the stdlib
/// scan over a byte prefix.
const CHAR_COUNT: &str = "axle_string_char_count_prefix";

/// Every `call` line in `ir` that names a symbol containing `needle`.
fn calls_naming(ir: &str, needle: &str) -> usize {
    ir.lines()
        .filter(|l| l.contains(" call ") && l.contains(needle))
        .count()
}

#[test]
fn test_string_byte_length_lowers_without_a_call() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O0).expect("O0 emit of the byte-walk sample");

    assert!(
        calls_naming(&ir, CHAR_COUNT) > 0,
        "the sample must read `length` too, or the assertion below compares \
         nothing; found no call to `{CHAR_COUNT}`"
    );
    assert_eq!(
        calls_naming(&ir, "byte_len"),
        0,
        "`byteLength` is a header read: it must emit no call. IR:\n{ir}"
    );
}

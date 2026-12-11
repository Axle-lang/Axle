//! IR-text guard for the shape `+` chains reach codegen in.
//!
//! A folded or flattened chain computes the same string as the left-folded
//! binary chain, so no exit code separates them; what differs is how many
//! allocations and copies run. Read with [`raw_ir_at`](super::support::raw_ir_at):
//! the property is what codegen was handed, not what the optimiser later
//! rearranged.
//!
//!   * `concat_all_constant_folds.axle` — every operand is a compile-time
//!     constant, so `main` holds no concatenation at all.
//!   * `concat_chain_flat_join.axle` — a chain with non-constant operands is one
//!     flat node, joined by a single `axle_string_concat_n`.

use axle_common::abi::{fn_name, mod_path, stdlib_symbol, symbol};

use axle_codegen::OptLevel;

use super::support::{call_needle, function_body, raw_ir_at};

const ALL_CONSTANT: &str = "tests/samples/compile_pass/strings/concat_all_constant_folds.axle";
const FLAT_CHAIN: &str = "tests/samples/compile_pass/strings/concat_chain_flat_join.axle";

/// The binary `a + b` concat shim, resolved from the table codegen resolves it
/// from so a rename lands here mechanically.
fn binary_concat_symbol() -> String {
    stdlib_symbol::mangle(mod_path::TEXT, fn_name::STRING_CONCAT_INTERNAL)
}

/// An all-constant chain is a literal: neither concat entry is called.
///
/// Reddens if the front end stops merging constant operands, which would put a
/// run-time `string_concat` (a pool allocation and a later free) back in `main`.
#[test]
fn test_all_constant_chain_emits_no_concatenation() {
    let ir = raw_ir_at(ALL_CONSTANT, OptLevel::O1);
    let main = function_body(&ir, "main");
    let binary = binary_concat_symbol();

    assert!(
        !main.contains(&call_needle(&binary)),
        "an all-constant chain must not call the binary `{binary}`:\n{main}"
    );
    assert!(
        !main.contains(&call_needle(symbol::STRING_CONCAT_N)),
        "an all-constant chain must not call `{}`:\n{main}",
        symbol::STRING_CONCAT_N
    );
}

/// A chain of five operands joins in one variadic call and no binary one.
///
/// Reddens if the front end stops flattening the left-nested `+` chain: the
/// binary shim would then appear once per `+`, copying the growing prefix each
/// time.
#[test]
fn test_mixed_chain_joins_in_one_variadic_call() {
    let ir = raw_ir_at(FLAT_CHAIN, OptLevel::O1);
    let body = function_body(&ir, "joinWavPath");
    let binary = binary_concat_symbol();

    assert_eq!(
        body.matches(&call_needle(symbol::STRING_CONCAT_N)).count(),
        1,
        "the whole chain must be one `{}` call:\n{body}",
        symbol::STRING_CONCAT_N
    );
    assert!(
        !body.contains(&call_needle(&binary)),
        "a flat chain must not fall back to the binary `{binary}`:\n{body}"
    );
}

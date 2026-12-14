//! IR-text guard: a function that branches and returns early, and only reads
//! through its own parameters, is declared read-only, so LLVM merges two calls on
//! the same operands — and the bounds trap inside it still fires.
//!
//! Sema's purity pass walks every path of the body and codegen files the stamp
//! on the declaration; the call itself is emitted as before. The pair per shape
//! is the point: the same-operand function must fall to one call and its
//! two-operand twin must keep two, or the first assertion would also pass on a
//! pipeline that deleted every call to `tap`.

use axle_codegen::OptLevel;

use super::support::{
    attribute_group, call_sites, emit_ir, function_body, ir_at, raw_ir_at, workspace_root,
};

const MERGES: &str = "tests/samples/compile_pass/optimize/purity_early_return_merges_calls.axle";
const KEEPS_TRAP: &str = "tests/samples/compile_pass/optimize/purity_early_return_keeps_trap.axle";

/// The read-only function with an early `return`.
const TAP: &str = "tap";

/// The runtime symbol the bounds guard calls on an out-of-range index.
const BOUNDS_TRAP: &str = "axle_panic_oob";

/// Calls to `tap` inside `function`'s body in the optimised module.
fn calls_to_tap_in(function: &str, level: OptLevel) -> usize {
    let ir = ir_at(MERGES, level);
    call_sites(function_body(&ir, function), &format!("@{TAP}(")).len()
}

/// The attribute is the compiler's statement, read on the raw module before any
/// pass could have rederived it.
#[test]
fn test_branching_body_is_declared_read_only() {
    let ir = raw_ir_at(MERGES, OptLevel::O1);
    let define = ir
        .lines()
        .find(|l| l.starts_with("define ") && l.contains(&format!("@{TAP}(")))
        .unwrap_or_else(|| panic!("the module defines `{TAP}`:\n{ir}"));
    let attributes = attribute_group(&ir, define);

    assert!(
        attributes.contains("memory(argmem: read)"),
        "a body that returns early over parameter reads is `argmem: read`:\n{attributes}"
    );
}

#[test]
fn test_two_calls_on_one_operand_merge_into_one() {
    for level in [OptLevel::O2, OptLevel::O3] {
        assert_eq!(
            calls_to_tap_in("sameOperand", level),
            1,
            "{level:?}: `tap(buf, k) + tap(buf, k)` is one call once the declaration claims argmem reads"
        );
    }
}

#[test]
fn test_two_calls_on_distinct_operands_are_not_merged() {
    for level in [OptLevel::O2, OptLevel::O3] {
        assert!(
            calls_to_tap_in("twoOperands", level) >= 2,
            "{level:?}: `tap(buf, k) + tap(buf, k + 1)` computes two values; merging them would be a miscompile"
        );
    }
}

/// The result of the out-of-range call is used, so the trap must survive: the
/// optimised `main` still reaches `tap` or the guard.
#[test]
fn test_the_trap_of_a_branching_reader_survives_optimisation() {
    for level in [OptLevel::O2, OptLevel::O3] {
        let ir = emit_ir(&workspace_root().join(KEEPS_TRAP), level)
            .unwrap_or_else(|e| panic!("{level:?} emit of {KEEPS_TRAP}: {e}"));
        let main = function_body(&ir, "main");
        let reaches_trap = [TAP, BOUNDS_TRAP]
            .iter()
            .any(|callee| main.contains(&format!("@{callee}(")));

        assert!(
            reaches_trap,
            "`main` must still reach the bounds trap at {level:?}:\n{main}"
        );
    }
}

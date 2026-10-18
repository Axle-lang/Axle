//! IR-text guard: a libm math call that writes nothing but `errno` is declared
//! without a memory effect, so LLVM merges two calls on the same operands.
//!
//! Axle exposes no `errno` and reads none, so the write `memory(errnomem: write)`
//! records is unobservable, and it is the only thing that kept `sin(x) + sin(x)`
//! at two calls. Sema's purity pass vouches for the symbol and codegen files the
//! stamp on the declaration; the call itself is emitted as before.
//!
//! The pair per operation is the point: the same-operand function must fall to
//! one call, and its two-operand twin must keep two, or the first assertion would
//! also pass on a pipeline that deleted every math call.

use axle_codegen::OptLevel;

use super::support::{call_sites, function_body, ir_at, raw_ir_at};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/libm_errno_only_merges_calls.axle";

/// Calls to `symbol` inside `function`'s body in the optimised module.
fn calls_in(function: &str, symbol: &str, level: OptLevel) -> usize {
    let ir = ir_at(SAMPLE, level);
    call_sites(function_body(&ir, function), &format!("@{symbol}(")).len()
}

#[test]
fn test_two_sin_calls_on_one_operand_merge_into_one() {
    for level in [OptLevel::O2, OptLevel::O3] {
        assert_eq!(
            calls_in("sinTwice", "sin", level),
            1,
            "{level:?}: `sin(x) + sin(x)` is one call once the declaration claims no memory effect"
        );
    }
}

#[test]
fn test_two_sin_calls_on_distinct_operands_stay_two() {
    for level in [OptLevel::O2, OptLevel::O3] {
        assert_eq!(
            calls_in("sinTwoOperands", "sin", level),
            2,
            "{level:?}: `sin(x) + sin(y)` computes two values; merging them would be a miscompile"
        );
    }
}

#[test]
fn test_two_pow_calls_on_the_same_operands_merge_into_one() {
    for level in [OptLevel::O2, OptLevel::O3] {
        assert_eq!(
            calls_in("powTwice", "pow", level),
            1,
            "{level:?}: `pow(x, 2.4) + pow(x, 2.4)` is one call"
        );
    }
}

#[test]
fn test_two_pow_calls_on_distinct_bases_stay_two() {
    for level in [OptLevel::O2, OptLevel::O3] {
        assert_eq!(
            calls_in("powTwoBases", "pow", level),
            2,
            "{level:?}: `pow(x, 2.4) + pow(y, 2.4)` computes two values"
        );
    }
}

/// The attribute is the compiler's statement, read on the raw module before any
/// pass could have rederived it: the declaration claims no memory effect and
/// names no `errno` location.
#[test]
fn test_libm_declaration_claims_no_memory_effect() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O1);
    let declare = ir
        .lines()
        .find(|l| l.starts_with("declare ") && l.contains("@sin("))
        .unwrap_or_else(|| panic!("the module declares `sin`:\n{ir}"));
    let group = declare
        .rsplit('#')
        .next()
        .and_then(|tail| tail.split_whitespace().next())
        .unwrap_or_else(|| panic!("`sin` names an attribute group: {declare}"));
    let attributes = ir
        .lines()
        .find(|l| l.starts_with(&format!("attributes #{group} =")))
        .unwrap_or_else(|| panic!("attribute group #{group} is declared"));
    assert!(
        attributes.contains("memory(none)") && !attributes.contains("errnomem"),
        "`sin` writes only `errno`, which Axle never reads:\n{attributes}"
    );
}

//! IR-text guard: a wide struct a callee only reads crosses the call behind a
//! pointer to a copy, not as an aggregate spread over scalar arguments.
//!
//! Read on the **raw** module, before LLVM's passes: the signature and the call
//! site are the compiler's statement, and once the optimiser has promoted the
//! pointer back into scalars the declaration it described is gone. The sample is
//! `param_readonly_struct_ir_shape.axle`; its `trace` still returns the struct by
//! value, which this convention leaves as it was.

use axle_codegen::OptLevel;
use axle_codegen_lowering::labels;

use super::support::raw_ir_at;

const SAMPLE: &str = "tests/samples/compile_pass/optimize/param_readonly_struct_ir_shape.axle";

/// The `define` line of `function` and the lines of its body.
fn definition_of<'a>(ir: &'a str, function: &str) -> (&'a str, Vec<&'a str>) {
    let mut lines = ir.lines();
    let define = lines
        .by_ref()
        .find(|l| l.starts_with("define ") && l.contains(&format!("@{function}(")))
        .unwrap_or_else(|| panic!("the module defines `{function}`"));
    let body = lines.take_while(|l| *l != "}").collect();
    (define, body)
}

/// The text of the first parameter in a `define` or `call` line naming `function`.
fn first_argument<'a>(line: &'a str, function: &str) -> &'a str {
    let after = line
        .split_once(&format!("@{function}("))
        .unwrap_or_else(|| panic!("the line names `{function}`: {line}"))
        .1;
    after.split(',').next().unwrap_or(after).trim_start()
}

#[test]
fn test_param_readonly_struct_wide_struct_only_read_is_a_readonly_noalias_pointer() {
    for level in [OptLevel::O0, OptLevel::O2, OptLevel::O3] {
        let ir = raw_ir_at(SAMPLE, level);
        let (define, _) = definition_of(&ir, "shade");
        let first = first_argument(define, "shade");

        assert!(
            first.starts_with("ptr "),
            "{level:?}: `shade` takes its struct behind a pointer, got `{first}`"
        );
    }

    let ir = raw_ir_at(SAMPLE, OptLevel::O2);
    let (define, _) = definition_of(&ir, "shade");
    let first = first_argument(define, "shade");

    assert!(
        first.contains("readonly") && first.contains("noalias"),
        "the callee never writes the copy and nothing else names it: `{first}`"
    );
}

#[test]
fn test_param_readonly_struct_callee_reads_fields_through_the_pointer() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O2);
    let (_, body) = definition_of(&ir, "shade");

    assert!(
        !body.iter().any(|l| l.contains("extractvalue")),
        "a field read is a load through the pointer, not an `extractvalue`:\n{}",
        body.join("\n")
    );
    assert!(
        body.iter().any(|l| l.contains("load ")),
        "the reads exist, which gives the assertion above its meaning"
    );
}

#[test]
fn test_param_readonly_struct_call_site_passes_the_address_of_a_copy() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O2);
    let (_, body) = definition_of(&ir, "main");
    let call = body
        .iter()
        .find(|l| l.contains("call ") && l.contains("@shade("))
        .unwrap_or_else(|| panic!("`main` calls `shade`:\n{}", body.join("\n")));

    assert!(
        first_argument(call, "shade").starts_with("ptr "),
        "the argument is a pointer: {call}"
    );
    assert!(
        ir.contains(labels::LL_READONLY_ARG_COPY),
        "the pointer addresses a slot of the caller's own, filled before the call"
    );
}

const FORWARDED: &str =
    "tests/samples/compile_pass/optimize/param_readonly_forwarded_ir_shape.axle";

/// The slots a function fills for the copies it makes of read-only arguments.
fn argument_copies(body: &[&str]) -> usize {
    body.iter()
        .filter(|l| l.contains(labels::LL_READONLY_ARG_COPY) && l.contains("alloca"))
        .count()
}

/// The name of the first parameter a `define` line declares, `%hit` in
/// `ptr noalias readonly %hit`.
fn first_parameter_name(define: &str, function: &str) -> String {
    first_argument(define, function)
        .split_whitespace()
        .last()
        .unwrap_or_else(|| panic!("`{function}` declares a first parameter: {define}"))
        .to_string()
}

#[test]
fn test_param_readonly_forwarded_call_passes_the_incoming_pointer() {
    for level in [OptLevel::O0, OptLevel::O2] {
        let ir = raw_ir_at(FORWARDED, level);
        let (define, body) = definition_of(&ir, "relay");
        let own = first_parameter_name(define, "relay");
        let call = body
            .iter()
            .find(|l| l.contains("call ") && l.contains("@shade("))
            .unwrap_or_else(|| panic!("`relay` calls `shade`:\n{}", body.join("\n")));

        assert!(
            first_argument(call, "shade").ends_with(&own),
            "{level:?}: the argument is `relay`'s own pointer `{own}`: {call}"
        );
        assert_eq!(
            argument_copies(&body),
            0,
            "{level:?}: a forwarded parameter fills no slot of its own:\n{}",
            body.join("\n")
        );
    }
}

#[test]
fn test_param_readonly_forwarded_local_copy_still_gets_its_own_slot() {
    let ir = raw_ir_at(FORWARDED, OptLevel::O2);
    let (define, body) = definition_of(&ir, "relay_copy");
    let own = first_parameter_name(define, "relay_copy");
    let call = body
        .iter()
        .find(|l| l.contains("call ") && l.contains("@shade("))
        .unwrap_or_else(|| panic!("`relay_copy` calls `shade`:\n{}", body.join("\n")));

    assert!(
        !first_argument(call, "shade").ends_with(&own),
        "a local is not the parameter, so it is not forwarded as it: {call}"
    );
    assert_eq!(
        argument_copies(&body),
        1,
        "the local's own copy is the one slot the call needs:\n{}",
        body.join("\n")
    );
}

const FORWARDED_TAIL: &str =
    "tests/samples/compile_pass/optimize/param_readonly_forwarded_tail_ir_shape.axle";

/// Whether the body of `function` calls `shade` with the `tail` qualifier.
fn calls_shade_as_tail(ir: &str, function: &str) -> bool {
    let (_, body) = definition_of(ir, function);
    body.iter()
        .any(|l| l.contains("tail call ") && l.contains("@shade("))
}

#[test]
fn test_param_readonly_forwarded_tail_call_carries_the_tail_qualifier() {
    for level in [OptLevel::O0, OptLevel::O2] {
        let ir = raw_ir_at(FORWARDED_TAIL, level);

        assert!(
            calls_shade_as_tail(&ir, "relay_tail"),
            "{level:?}: the forwarded storage is the caller's caller's, so the jump may happen"
        );
    }
}

#[test]
fn test_param_readonly_forwarded_tail_call_over_a_local_copy_stays_a_plain_call() {
    let ir = raw_ir_at(FORWARDED_TAIL, OptLevel::O2);

    assert!(
        !calls_shade_as_tail(&ir, "relay_copy_tail"),
        "the local's copy lives in this frame, which a jump would release"
    );
}

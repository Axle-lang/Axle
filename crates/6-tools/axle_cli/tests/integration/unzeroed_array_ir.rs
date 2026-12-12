//! Whether an array allocation clears its slots is a fact the IR states.
//!
//! A zeroed buffer is one `calloc`; an `unzeroed` scalar buffer is a plain
//! `malloc` and nothing clears it afterwards; an `unzeroed` buffer of owning
//! elements is zeroed all the same, because its teardown visits every slot.
//! Read raw: the point is what codegen emitted for each choice, and the sample
//! keeps one allocation per function so none is read through another's.

use axle_codegen::OptLevel;

use axle_common::abi::symbol;

use axle_codegen_lowering::labels;

use super::support::{call_needle, function_body, raw_ir, raw_ir_at};

const SAMPLE: &str = "tests/samples/compile_pass/unsafe/\
     unzeroed_array_start_is_visible_in_the_ir.axle";

const POINTER_SAMPLE: &str =
    "tests/samples/compile_pass/arrays/count_changed_through_a_pointer_stays_zeroed.axle";

fn calls(body: &str, callee: &str) -> bool {
    body.lines()
        .any(|line| line.contains("call ") && line.contains(&call_needle(callee)))
}

fn clears_after_allocating(body: &str) -> bool {
    body.contains("llvm.memset") && !calls(body, symbol::CALLOC)
}

fn names_the_allocation(body: &str) -> bool {
    body.contains(&format!("%{}", labels::LL_NEW_ARRAY))
}

#[test]
fn test_zeroed_array_allocates_through_calloc() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O0);
    let body = function_body(&ir, "zeroed");
    assert!(names_the_allocation(body), "{body}");
    assert!(calls(body, symbol::CALLOC), "{body}");
    assert!(!calls(body, symbol::MALLOC), "{body}");
}

#[test]
fn test_unzeroed_scalar_array_allocates_through_malloc_and_is_never_cleared() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O0);
    let body = function_body(&ir, "unzeroed");
    assert!(names_the_allocation(body), "{body}");
    assert!(calls(body, symbol::MALLOC), "{body}");
    assert!(!calls(body, symbol::CALLOC), "{body}");
    assert!(
        !body.contains("llvm.memset"),
        "an unzeroed buffer must not be cleared after the allocation:\n{body}"
    );
}

#[test]
fn test_unzeroed_array_of_owning_elements_is_zeroed_anyway() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O0);
    let body = function_body(&ir, "owning");
    assert!(
        calls(body, symbol::CALLOC) || clears_after_allocating(body),
        "an owning element's slots must read null at teardown:\n{body}"
    );
}

/// A count whose address is taken can change behind the fill loop's back, so the
/// buffer it sizes keeps its zero-fill.
#[test]
fn test_a_count_changed_through_a_pointer_leaves_the_buffer_zeroed() {
    let ir = raw_ir(POINTER_SAMPLE);
    let body = function_body(&ir, "grownThroughPointer");
    assert!(calls(body, symbol::CALLOC), "{body}");
    assert!(!calls(body, symbol::MALLOC), "{body}");
}

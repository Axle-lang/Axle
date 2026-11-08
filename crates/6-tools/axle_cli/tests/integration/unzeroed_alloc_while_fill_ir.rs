//! IR-text guard: a buffer a counted `while` loop fills completely is a `malloc`,
//! and a control buffer read ahead of its fill stays a `calloc`.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, function_body, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/unzeroed_alloc_while_fill.axle";

#[test]
fn test_counted_while_fill_allocates_without_zeroing_and_the_read_buffer_still_does() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1)
        .unwrap_or_else(|e| panic!("O1 emit of {SAMPLE}: {e}"));
    let main = function_body(&ir, "main");
    let callocs = main.matches("@calloc(").count();
    let mallocs = main.matches("@malloc(").count();
    assert_eq!(
        (mallocs, callocs),
        (1, 1),
        "the filled buffer is a malloc, the one read before its fill a calloc:\n{main}"
    );
}

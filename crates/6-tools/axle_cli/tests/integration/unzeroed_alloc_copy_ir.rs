//! IR-text guard: an array a copy loop fills completely is allocated without
//! zeroing, and one the copy leaves a tail of is still zeroed.
//!
//! The copy loop is a `memcpy` by the time the zeroing is judged, so this holds
//! the two passes together where the unit tests hold each alone.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, function_body, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/unzeroed_alloc_copy.axle";

#[test]
fn test_copy_of_the_whole_buffer_allocates_without_zeroing_and_a_shorter_one_zeroes() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1)
        .unwrap_or_else(|e| panic!("O1 emit of {SAMPLE}: {e}"));

    for (function, zeroes) in [("copied", false), ("padded", true)] {
        let body = function_body(&ir, function);
        assert!(
            body.contains("llvm.memcpy"),
            "{function} copies in bulk:\n{body}"
        );
        assert_eq!(body.contains("@calloc("), zeroes, "{function}:\n{body}");
        assert_eq!(body.contains("@malloc("), !zeroes, "{function}:\n{body}");
    }
}

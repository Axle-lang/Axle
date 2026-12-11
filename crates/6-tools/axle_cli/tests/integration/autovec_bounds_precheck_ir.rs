//! IR-shape guard: a vectorised loop over a buffer whose scalar access was
//! guarded traps before its first lane, not after.
//!
//! The vector lane loads carry no per-access guard, so a guarded scalar
//! access rewritten into one must be restated as a precheck on the vector
//! main loop. `sum_n(a, 100)` over a four-element `a` is the program the
//! rewrite broke: the lanes read `a[0..96]` unguarded and only the scalar
//! tail trapped. Whether that over-read faults depends on what the allocator
//! put after `a`, so the run is not a reliable guard — the order of the trap
//! and the first lane load in the emitted IR is.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// The reduction form: `total = total + a[i]`.
const REDUCTION: &str = "tests/samples/compile_pass/arrays/loop_hoist_bound_traps.axle";

/// The store form: `dst[i] = src[i] + 7`.
const STORE: &str = "tests/samples/compile_pass/arrays/vectorised_store_bound_traps.axle";

/// The body of `@name` in `ir`.
fn function_body<'a>(ir: &'a str, name: &str) -> &'a str {
    let head = format!("@{name}(");
    let start = ir
        .lines()
        .position(|l| l.starts_with("define") && l.contains(&head))
        .unwrap_or_else(|| panic!("no definition of @{name} in the IR"));
    let offset: usize = ir.lines().take(start).map(|l| l.len() + 1).sum();
    let rest = &ir[offset..];
    let end = rest.find("\n}").unwrap_or(rest.len());
    &rest[..end]
}

/// Asserts that `function` in `sample` raises its bounds trap before its first
/// vector lane load.
fn assert_traps_before_the_first_lane(sample: &str, function: &str) {
    let ir = emit_ir_raw(&workspace_root().join(sample), OptLevel::default())
        .expect("the sample must compile");
    let body = function_body(&ir, function);
    let first_lane = body.find("load <").unwrap_or_else(|| {
        panic!("`{function}` must be vectorised — without a vector load this guard asks nothing")
    });
    let first_trap = body
        .find(&format!("@{}", symbol::PANIC_OOB))
        .unwrap_or_else(|| {
            panic!("`{function}` indexes a parameter, so it must carry a bounds trap")
        });
    assert!(
        first_trap < first_lane,
        "the vector lanes read a buffer before any bounds trap — a guarded access \
         rewritten into an unguarded lane load:\n{body}"
    );
}

#[test]
fn test_vectorised_reduction_over_a_guarded_buffer_traps_before_its_first_lane() {
    assert_traps_before_the_first_lane(REDUCTION, "sum_n");
}

#[test]
fn test_vectorised_store_over_guarded_buffers_traps_before_its_first_lane() {
    assert_traps_before_the_first_lane(STORE, "scale");
}

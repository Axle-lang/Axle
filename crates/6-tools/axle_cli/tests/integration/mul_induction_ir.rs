//! The multiplicative trip bound reaches the back-edge weight.
//!
//! `hir_analyses::mul_induction` proves how many times a capacity-doubling
//! loop can run, and the only thing that consumes the proof is the
//! `!prof` branch weight on the loop's back-edge. So the weight in the
//! pre-optimiser module is the whole observable difference: a bound that
//! is never stamped and a bound codegen never reads look identical from
//! the source, and both produce a program that runs correctly.
//!
//! The pass has already been caught not firing once. Its recogniser read
//! the loop body's `stmts`, but lowering parks a block's last expression
//! in `result` — so `while (c) { x = x * 2; }` arrived as an *empty*
//! statement list and every real loop answered "not recognised" while
//! hand-built HIR tests passed. The weight is what exposed that, which is
//! why the guard is written against the emitted module rather than the
//! analysis.
//!
//! The two halves differ only by the positivity floor, so the control half
//! is what makes the first assertion mean something: a pass that stamped
//! every doubling loop regardless of positivity would pass the first
//! assertion and fail the second.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const BOUNDED: &str = "tests/samples/compile_pass/optimize/doubling_loop_is_trip_bounded.axle";
const UNPROVEN: &str =
    "tests/samples/compile_pass/optimize/doubling_loop_without_a_floor_is_unbounded.axle";

/// The weight an unclassified loop's back-edge carries
/// (`branch_weights::UNKNOWN_LOOP_BACKEDGE_WEIGHT`, against a not-taken
/// weight of 1).
const UNCLASSIFIED: &str = r#"!"branch_weights", i32 1024, i32 1"#;

/// `16` doubled while it fits in `i64` — the bound the floor
/// `if (newcap < 16) { newcap = 16; }` supports. Pinned exactly: a change
/// in the arithmetic that silently loosened the bound towards the
/// unclassified default would otherwise pass unnoticed.
const BOUND_FROM_A_FLOOR_OF_16: &str = r#"!"branch_weights", i32 58, i32 1"#;

/// A doubling loop whose entry value a floor proves positive is weighted
/// by that bound, not by the unclassified default.
#[test]
fn mul_induction_bounds_a_doubling_loop_behind_a_positivity_floor() {
    let ir = emit_ir(&workspace_root().join(BOUNDED), OptLevel::O1).expect("O1 emit bounded grow");

    assert!(
        ir.contains(BOUND_FROM_A_FLOOR_OF_16),
        "the doubling loop's back-edge must carry the proven bound \
         ({BOUND_FROM_A_FLOOR_OF_16}):\n{ir}"
    );
}

/// The same loop with no floor in front of it proves nothing: from `0` the
/// multiplication never moves and the loop does not terminate, so the
/// weight must stay the unclassified default.
#[test]
fn mul_induction_leaves_a_doubling_loop_without_positivity_unclassified() {
    let ir =
        emit_ir(&workspace_root().join(UNPROVEN), OptLevel::O1).expect("O1 emit unproven grow");

    assert!(
        ir.contains(UNCLASSIFIED),
        "a doubling loop with no positivity proof must keep the \
         unclassified back-edge weight ({UNCLASSIFIED}):\n{ir}"
    );
    assert!(
        !ir.contains(BOUND_FROM_A_FLOOR_OF_16),
        "no multiplicative bound may be claimed without a positivity \
         proof — the loop could run forever:\n{ir}"
    );
}

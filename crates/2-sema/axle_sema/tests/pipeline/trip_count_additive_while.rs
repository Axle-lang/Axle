//! `trip_count` bounding a `while` whose counter steps by a literal, read off a
//! lowered program. The prover's own tests build the loop by hand; this one
//! checks that the counter, its declaration and its step arrive in the shapes
//! sema produces, and that each twin which breaks one condition stays
//! unproven.
//!
//! `AutoVectorize` and `InlineTrivial` are off so the loop reaches the stamp as
//! written.

use std::num::NonZeroU32;

use axle_hir_core::verdict::HirTripCount;

use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema::Transform;

use super::analyze_code_without_transforms;

/// The counter's step, an early exit and the second cursor the exit test
/// reads: the body the twins below vary one condition of.
const STEP_AND_EXIT: &str = "guard = guard + 1;\n\
     if (a[i] == target) { break; }\n\
     i = i + 1;";

/// `walk` with the loop's initial value, condition and body chosen by the test.
fn walk(init: &str, condition: &str, body: &str) -> String {
    format!(
        "fn walk(a : i32[], target : i32, limit : i32, start : i32) : i32 {{\n\
             var guard : i32 = {init};\n\
             var i : i32 = 0;\n\
             while ({condition}) {{\n\
                 {body}\n\
             }}\n\
             return guard;\n\
         }}\n"
    )
}

/// The trip count stamped on every `while` of `walk`, in source order.
fn stamps(source: &str) -> Vec<HirTripCount> {
    struct Collector {
        stamped: Vec<HirTripCount>,
    }
    impl HirVisit for Collector {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::While(w) = &stmt.kind {
                self.stamped.push(w.meta.trip_count);
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let disabled = [Transform::AutoVectorize, Transform::InlineTrivial];
    let program: HirProgram =
        analyze_code_without_transforms(source, &disabled).expect("the fixture compiles");
    let function = program
        .functions
        .iter()
        .find(|f| f.name == "walk")
        .expect("the fixture defines `walk`");
    let mut collector = Collector {
        stamped: Vec::new(),
    };
    collector.visit_block(&function.body);
    collector.stamped
}

fn at_most(n: u32) -> Vec<HirTripCount> {
    vec![HirTripCount::AtMost(
        NonZeroU32::new(n).expect("the bound is non-zero"),
    )]
}

fn unknown() -> Vec<HirTripCount> {
    vec![HirTripCount::Unknown]
}

/// A literal limit, a counter set to zero, one step, an early `break`: the count
/// is bounded by the limit.
#[test]
fn test_trip_count_counter_below_a_literal_limit_is_bounded() {
    assert_eq!(
        stamps(&walk("0", "guard < 6000", STEP_AND_EXIT)),
        at_most(6000)
    );
}

#[test]
fn test_trip_count_inclusive_counter_test_counts_the_endpoint() {
    assert_eq!(
        stamps(&walk("0", "guard <= 6000", STEP_AND_EXIT)),
        at_most(6001)
    );
}

#[test]
fn test_trip_count_step_of_two_halves_the_bound() {
    let body = "guard = guard + 2;\n\
         if (a[i] == target) { break; }\n\
         i = i + 1;";
    assert_eq!(stamps(&walk("0", "guard < 6000", body)), at_most(3000));
}

#[test]
fn test_trip_count_counter_started_above_zero_shortens_the_bound() {
    assert_eq!(
        stamps(&walk("100", "guard < 6000", STEP_AND_EXIT)),
        at_most(5900)
    );
}

/// A limit that is a value, not a literal, has no bound.
#[test]
fn test_trip_count_counter_below_a_runtime_limit_is_unknown() {
    assert_eq!(
        stamps(&walk("0", "guard < limit", STEP_AND_EXIT)),
        unknown()
    );
}

/// A counter that starts at a value has no start to count from.
#[test]
fn test_trip_count_counter_started_from_a_parameter_is_unknown() {
    assert_eq!(
        stamps(&walk("start", "guard < 6000", STEP_AND_EXIT)),
        unknown()
    );
}

#[test]
fn test_trip_count_two_steps_are_unknown() {
    let body = "guard = guard + 1;\n\
         guard = guard + 1;\n\
         i = i + 1;";
    assert_eq!(stamps(&walk("0", "guard < 6000", body)), unknown());
}

/// A step under an `if` does not run on every iteration.
#[test]
fn test_trip_count_conditional_step_is_unknown() {
    let body = "if (a[i] == target) { guard = guard + 1; }\n\
         i = i + 1;";
    assert_eq!(stamps(&walk("0", "guard < 6000", body)), unknown());
}

/// A `continue` ahead of the step lets the counter stand still.
#[test]
fn test_trip_count_continue_before_the_step_is_unknown() {
    let body = "if (a[i] == target) { continue; }\n\
         guard = guard + 1;\n\
         i = i + 1;";
    assert_eq!(stamps(&walk("0", "guard < 6000", body)), unknown());
}

/// A second write to the counter anywhere in the body moves it off its line.
#[test]
fn test_trip_count_counter_reset_in_the_body_is_unknown() {
    let body = "guard = guard + 1;\n\
         if (a[i] == target) { guard = 0; }\n\
         i = i + 1;";
    assert_eq!(stamps(&walk("0", "guard < 6000", body)), unknown());
}

/// A counter that falls never reaches an upper limit.
#[test]
fn test_trip_count_falling_counter_is_unknown() {
    let body = "guard = guard - 1;\n\
         i = i + 1;";
    assert_eq!(stamps(&walk("0", "guard < 6000", body)), unknown());
}

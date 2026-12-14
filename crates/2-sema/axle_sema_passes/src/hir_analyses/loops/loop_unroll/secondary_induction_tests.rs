//! A counter the body steps in lockstep with the loop is not a scatter, end to
//! end through the real schedule.
//!
//! Each fixture is read against a twin that differs in one write: the twin
//! shows the loop would have been boosted, so a missing boost in the subject is
//! the counter being recognised and not some other rule declining.

use axle_common::limits::RANDOM_ACCESS_UNROLL_FACTOR_NONZERO;
use axle_hir_core::verdict::LoopUnrollDirective;

use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use crate::tests::analyze_code;

/// Every `for-of` directive in the user's functions, in source order.
struct ForOfDirectives {
    found: Vec<LoopUnrollDirective>,
}

impl HirVisit for ForOfDirectives {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::ForOf(for_of) = &stmt.kind {
            self.found.push(for_of.meta.unroll_directive);
        }
        walk_hir_stmt(self, stmt);
    }
}

fn directives_of(source: &str) -> Vec<LoopUnrollDirective> {
    let program = analyze_code(source).expect("the fixture must analyse");
    let mut directives = ForOfDirectives { found: Vec::new() };
    for function in program.iter_user_functions() {
        directives.visit_block(&function.body);
    }
    directives.found
}

fn boosted() -> LoopUnrollDirective {
    LoopUnrollDirective::Boost(RANDOM_ACCESS_UNROLL_FACTOR_NONZERO)
}

/// The colour conversion's shape: three reads at a stride of three through a
/// second counter, the counter stepped once at the end of the body.
/// `extra_step` is spliced after the step.
fn colour_conversion(extra_step: &str) -> String {
    format!(
        r#"
fn convert(pixels : u8[], mut out : u8[], width : i32, row : i32) : void {{
    var source : i32 = row * width * 3;
    for (x of 0..width) {{
        let red : i32 = pixels[source] as i32;
        let green : i32 = pixels[source + 1] as i32;
        let blue : i32 = pixels[source + 2] as i32;
        out[x] = (red + green + blue) as u8;
        source = source + 3;
        {extra_step}
    }}
}}

fn main() : i32 {{
    return 0;
}}
"#
    )
}

#[test]
fn test_loop_unroll_counter_stepped_once_per_turn_is_not_boosted() {
    assert_eq!(
        directives_of(&colour_conversion("")),
        vec![LoopUnrollDirective::Inherit]
    );
}

/// The counter is also stepped under a condition, so it no longer advances once
/// per turn and its reads are a scatter again.
#[test]
fn test_loop_unroll_counter_stepped_twice_is_boosted() {
    assert_eq!(
        directives_of(&colour_conversion("if (x > 4) { source = source + 1; }")),
        vec![boosted()]
    );
}

/// A table read through a loaded value stays the loop the boost exists for.
#[test]
fn test_loop_unroll_histogram_read_is_boosted() {
    let source = r#"
fn histogram(data : u8[], mut hist : i32[], n : i32) : void {
    for (i of 0..n) {
        hist[data[i] as i32] = hist[data[i] as i32] + 1;
    }
}

fn main() : i32 {
    return 0;
}
"#;
    assert_eq!(directives_of(source), vec![boosted()]);
}

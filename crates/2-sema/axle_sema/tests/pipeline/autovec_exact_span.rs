//! The vector form of a loop is bounded by arithmetic over the range's ends,
//! which wraps on a range the scalar loop walks correctly: an inclusive range
//! whose last value is the largest its counter holds has no value above it.
//! Where the bounds do not prove that arithmetic exact, the rewrite keeps the
//! source loop behind the test that tells. Compiled from source.

use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::analyze_code;

/// The loops of a rewritten body, by kind: a `for` is a vector loop, a
/// `for … of` the scalar remainder or the source loop kept whole.
#[derive(Default)]
struct Loops {
    vector: usize,
    scalar: usize,
}

impl HirVisit for Loops {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::ForLoop(_) => self.vector += 1,
            HirStmtKind::ForOf(_) => self.scalar += 1,
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

fn loops_of(signature: &str, range: &str) -> Loops {
    let source = format!(
        "fn update(mut d : f32[], s : f32[], {signature}) : void {{
    for (i of {range}) {{ d[i] = d[i] + s[i]; }}
}}
"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    let update = program
        .functions
        .iter()
        .find(|f| f.name == "update")
        .expect("the fixture declares `update`");
    let mut loops = Loops::default();
    loops.visit_block(&update.body);
    loops
}

/// The remainder alone: an exclusive range from zero needs no test.
#[test]
fn test_autovec_exact_span_exclusive_range_from_zero_keeps_no_source_loop() {
    let loops = loops_of("n : i32", "0..n");
    assert!(loops.vector > 0);
    assert_eq!(loops.scalar, 1);
}

/// The remainder and the source loop: `hi + 1` may not exist.
#[test]
fn test_autovec_exact_span_inclusive_range_keeps_the_source_loop_behind_a_test() {
    let loops = loops_of("hi : i32", "0..=hi");
    assert!(loops.vector > 0);
    assert_eq!(loops.scalar, 2);
}

/// A literal last value below the top of the type proves the end exists, and
/// the count fills its lanes: no source loop and no remainder.
#[test]
fn test_autovec_exact_span_inclusive_literal_range_keeps_no_source_loop() {
    let loops = loops_of("n : i32", "0..=63");
    assert!(loops.vector > 0);
    assert_eq!(loops.scalar, 0);
}

/// `0..=2147483647` is the top of an `i32`: `hi + 1` has no value of the type,
/// so the vector form must sit behind the test that keeps the source loop, and
/// the source loop must be there for the test to fall back to.
#[test]
fn test_autovec_exact_span_inclusive_range_at_the_counter_top_keeps_the_source_loop() {
    let loops = loops_of("n : i32", "0..=2147483647");
    assert!(loops.vector > 0, "the vector form is still built");
    assert_eq!(loops.scalar, 1, "the source loop is the fallback");
}

/// The same body without an indexed access to guard: the range arithmetic is
/// the only premise, so the test reads what it proves.
fn reduction_loops_of(signature: &str, range: &str) -> Loops {
    let source = format!(
        "fn update({signature}) : i32 {{
    var total : i32 = 0;
    for (i of {range}) {{ total = total + 1; }}
    return total;
}}
"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    let update = program
        .functions
        .iter()
        .find(|f| f.name == "update")
        .expect("the fixture declares `update`");
    let mut loops = Loops::default();
    loops.visit_block(&update.body);
    loops
}

/// Two literal bounds are not a proof that `hi - lo` fits the counter: above a
/// negative first value the subtraction can leave the type, so the vector form
/// stays behind the test that keeps the source loop beside the remainder.
#[test]
fn test_autovec_exact_span_negative_literal_start_keeps_the_source_loop() {
    let loops = reduction_loops_of("n : i32", "-2147483000..1001");
    assert!(loops.vector > 0, "the vector form is still built");
    assert_eq!(loops.scalar, 2, "the source loop is the tested fallback");
}

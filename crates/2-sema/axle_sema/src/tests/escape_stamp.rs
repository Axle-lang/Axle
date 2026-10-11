//! The escape verdict, read off a program the real front end produced.
//!
//! Its companions are the three `drop_insertion` unit tests that pin the
//! *reading* (confined → registered, escaping → not, unstamped → refused). Those
//! build HIR by hand, which proves only that the code agrees with a model of
//! sema; these compile source, so the two together say the fact is both correct
//! and correctly read.

use axle_hir::visitor::{walk_hir_block, HirVisit};
use axle_hir::{visitor, AllocEscape, HirExpr, HirExprKind, HirProgram};

use super::analyze_code;

/// The verdict on every allocation of the named function, in body order.
///
/// Reads both `HeapAlloc` and `StackAlloc`: the promotion rewrites the *kind*
/// of a confined site and leaves the payload — and its stamp — alone, which is
/// what makes the fact survivable independently of whether it ran.
fn verdicts(program: &HirProgram, function: &str) -> Vec<AllocEscape> {
    struct Collect(Vec<AllocEscape>);
    impl HirVisit for Collect {
        fn visit_expr(&mut self, expr: &HirExpr) {
            match &expr.kind {
                HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => self.0.push(a.escape),
                _ => {}
            }
            visitor::walk_hir_expr(self, expr);
        }
    }
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .unwrap_or_else(|| panic!("no function named {function}"));
    let mut c = Collect(Vec::new());
    walk_hir_block(&mut c, &f.body);
    c.0
}

/// A `new T()` that nothing outside the function can reach is `Confined`, and a
/// returned one `Escapes`.
///
/// The two live in one source so they share every other condition — same
/// optimisation level, same class, same shape of body — and differ in the one
/// thing the analysis is about.
#[test]
fn test_escape_stamp_separates_a_returned_allocation_from_a_local_one() {
    let program = analyze_code(
        "class Box { pub(file) v : i64; }\n\
         fn kept() : Box { let mut b = new Box(); b.v = 1; return b; }\n\
         fn dropped() : i64 { let mut b = new Box(); b.v = 2; return b.v; }\n",
    )
    .expect("the fixture compiles");

    assert_eq!(
        verdicts(&program, "kept"),
        vec![AllocEscape::Escapes],
        "a returned allocation outlives the frame that made it"
    );
    assert_eq!(
        verdicts(&program, "dropped"),
        vec![AllocEscape::Confined],
        "an allocation only a scalar read leaves the frame with dies with it"
    );
}

/// **No allocation is left unanswered.** The verdict is what `drop_insertion`
/// reads to decide who owes a release, and `Unproven` is not a third answer it
/// can act on — registering a release for every survivor double-frees, and
/// registering none leaks.
#[test]
fn test_escape_stamp_leaves_no_allocation_unproven() {
    let program = analyze_code(
        // `next` is `Node | null`: a link that is genuinely optional, which is
        // what keeps a class with a self-referential field out of E0740.
        "class Node { pub(file) v : i64; pub(file) next : Node | null; }\n\
         pub fn chain(n : i64) : i64 {\n\
             let mut head = new Node();\n\
             head.v = n;\n\
             let mut tail = new Node();\n\
             tail.v = n + 1;\n\
             head.next = tail;\n\
             return head.v + tail.v;\n\
         }\n",
    )
    .expect("the fixture compiles");

    let seen = verdicts(&program, "chain");
    assert!(!seen.is_empty(), "the fixture must allocate at all");
    assert!(
        seen.iter().all(|v| !v.is_unproven()),
        "every allocation carries a verdict: {seen:?}"
    );
}

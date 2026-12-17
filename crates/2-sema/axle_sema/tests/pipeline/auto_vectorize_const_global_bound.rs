//! `for (i of 0..N)` with a top-level `const N` vectorises exactly as a
//! literal-bound range does. Compiled from source, since the `Global` bound is
//! the shape the front end produces.

use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::analyze_code;

/// Whether a `HirStmtKind::ForLoop` appears: source ranges are always `for-of`,
/// so one is the vector main loop `hir_passes::loops::auto_vectorize::leave` built.
struct HasVectorMainLoop(bool);

impl HirVisit for HasVectorMainLoop {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::ForLoop(_)) {
            self.0 = true;
        }
        walk_hir_stmt(self, stmt);
    }
}

fn vectorised(source: &str, function: &str) -> bool {
    let program = analyze_code(source).expect("the fixture compiles");
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .unwrap_or_else(|| panic!("no function named {function}"));
    let mut probe = HasVectorMainLoop(false);
    probe.visit_block(&f.body);
    probe.0
}

#[test]
fn test_auto_vectorize_const_global_bound_vectorises_the_loop() {
    let src = "\
        const N : i32 = 64;\n\
        fn f(mut d : i32[], s : i32[]) : void {\n\
            for (i of 0..N) {\n\
                d[i] = s[i] + 1;\n\
            }\n\
        }\n";
    assert!(
        vectorised(src, "f"),
        "a for-of ranging over a const global must vectorise"
    );
}

/// Non-vacuity: the same body with a literal bound vectorises.
#[test]
fn test_auto_vectorize_literal_bound_vectorises_the_loop() {
    let src = "\
        fn f(mut d : i32[], s : i32[]) : void {\n\
            for (i of 0..64) {\n\
                d[i] = s[i] + 1;\n\
            }\n\
        }\n";
    assert!(
        vectorised(src, "f"),
        "the literal-bound sibling of the const-global fixture must vectorise"
    );
}

/// An exact `s[i] + 1` over elements of unknown value can overflow, so it keeps
/// its trap and the loop stays scalar: a vector add cannot report which lane
/// overflowed.
#[test]
#[ignore = "guards PlainOverflow::Traps; the plain operator wraps"]
fn test_auto_vectorize_unproven_exact_sum_stays_scalar() {
    let src = "\
        const N : i32 = 64;\n\
        fn f(mut d : i32[], s : i32[]) : void {\n\
            for (i of 0..N) {\n\
                d[i] = s[i] + 1;\n\
            }\n\
        }\n";
    assert!(
        !vectorised(src, "f"),
        "an overflow trap cannot ride along in a vector lane"
    );
}

/// `d[i] = i` never vectorises: the probe can say "no".
#[test]
fn test_auto_vectorize_const_global_bound_scalar_body_stays_scalar() {
    let src = "\
        const N : i32 = 64;\n\
        fn f(mut d : i32[]) : void {\n\
            for (i of 0..N) {\n\
                d[i] = i;\n\
            }\n\
        }\n";
    assert!(
        !vectorised(src, "f"),
        "a value use of the induction must stay scalar"
    );
}

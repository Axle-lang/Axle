//! A buffer whose declaration fixes its count gets its guard from the
//! length-source completion, which runs after the vectoriser: the vector loop
//! must restate that guard all the same, or its lanes read past the buffer
//! before the scalar remainder traps. Compiled from source, because the
//! lowering stamp the vectoriser sees is the front end's.

use axle_hir_core::verdict::HirLenSource;

use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::analyze_code;

/// The elements `seen` is declared with.
const DECLARED_COUNT: u64 = 1000;

/// `seen` read up to a bound nothing relates to its count, written as `FORM`.
const TEMPLATE: &str = "
fn total(n : i64) : i64 {
    var seen : i64[1000] = i64[1000];
    var z : i64 = 0;
    FORM
    return z;
}
fn main() : i32 {
    return total(1500) as i32;
}
";

const FOR_OF: &str = "for (i of 0..n) { z = z + seen[i]; }";

const COUNTED_WHILE: &str = "var i : i64 = 0; while (i < n) { z = z + seen[i]; i = i + 1; }";

/// The length sources of the restated guards of every vector loop.
#[derive(Default)]
struct RestatedGuards {
    sources: Vec<HirLenSource>,
    vector_loops: usize,
}

impl HirVisit for RestatedGuards {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::ForLoop(looped) = &stmt.kind {
            self.vector_loops += 1;
            self.sources.extend(
                looped
                    .bounds_prechecks
                    .iter()
                    .map(|precheck| precheck.len_source),
            );
        }
        walk_hir_stmt(self, stmt);
    }
}

fn restated_guards(form: &str) -> RestatedGuards {
    let program: HirProgram =
        analyze_code(&TEMPLATE.replace("FORM", form)).expect("the fixture compiles");
    let total = program
        .functions
        .iter()
        .find(|f| f.name == "total")
        .expect("the fixture declares `total`");
    let mut guards = RestatedGuards::default();
    guards.visit_block(&total.body);
    guards
}

#[test]
fn test_vectorised_read_of_a_declared_buffer_restates_its_guard() {
    let guards = restated_guards(FOR_OF);
    assert!(guards.vector_loops > 0, "the read loop is vectorised");
    assert!(
        guards
            .sources
            .contains(&HirLenSource::Const(DECLARED_COUNT)),
        "the vector loop checks the declared count before its lanes run: {:?}",
        guards.sources
    );
}

#[test]
fn test_vectorised_counted_while_over_a_declared_buffer_restates_its_guard() {
    let guards = restated_guards(COUNTED_WHILE);
    assert!(guards.vector_loops > 0, "the counted while is vectorised");
    assert!(
        guards
            .sources
            .contains(&HirLenSource::Const(DECLARED_COUNT)),
        "the vector loop checks the declared count before its lanes run: {:?}",
        guards.sources
    );
}

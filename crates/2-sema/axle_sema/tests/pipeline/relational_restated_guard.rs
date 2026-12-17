//! The vector form of a loop restates each owed guard once, against the end of
//! the range. The relational analysis judges that guard as the access at the
//! range's last index: a relation that dominates the loop removes it, and
//! without one it stays. Compiled from source, because the guard is written by
//! the vectoriser and removed by a later analysis.

use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::analyze_code;

/// `a` read up to `n`, the loop written as `LOOP`; `n` reaches `total` through
/// a call no caller-side relation crosses.
const TEMPLATE: &str = "
fn opaque(k : i64) : i64 {
    var r : i64 = 0;
    var j : i64 = 0;
    while (j < k) {
        r = r + 20;
        j = j + 1;
    }
    return r;
}
fn total(a : i64[], n : i64) : i64 {
    var z : i64 = 0;
    LOOP
    return z;
}
fn main() : i32 {
    var xs : i64[] = new i64[64];
    return total(xs, opaque(3)) as i32;
}
";

const UNRELATED: &str = "for (i of 0..n) { z = z + a[i]; }";

const DOMINATED: &str = "if (n <= a.length) { for (i of 0..n) { z = z + a[i]; } }";

/// The guards the vector loops of a body still carry.
#[derive(Default)]
struct KeptGuards {
    guards: usize,
    vector_loops: usize,
}

impl HirVisit for KeptGuards {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::ForLoop(looped) = &stmt.kind {
            self.vector_loops += 1;
            self.guards += looped.bounds_prechecks.len();
        }
        walk_hir_stmt(self, stmt);
    }
}

fn kept_guards(form: &str) -> KeptGuards {
    let program: HirProgram =
        analyze_code(&TEMPLATE.replace("LOOP", form)).expect("the fixture compiles");
    let total = program
        .functions
        .iter()
        .find(|f| f.name == "total")
        .expect("the fixture declares `total`");
    let mut kept = KeptGuards::default();
    kept.visit_block(&total.body);
    kept
}

#[test]
fn test_relational_restated_guard_with_no_dominating_relation_is_kept() {
    let kept = kept_guards(UNRELATED);
    assert!(kept.vector_loops > 0, "the read loop is vectorised");
    assert!(
        kept.guards > 0,
        "nothing relates `n` to the buffer's length"
    );
}

#[test]
fn test_relational_restated_guard_under_a_dominating_relation_is_removed() {
    let kept = kept_guards(DOMINATED);
    assert!(kept.vector_loops > 0, "the read loop is vectorised");
    assert_eq!(
        kept.guards, 0,
        "`n <= a.length` proves the range's last index"
    );
}

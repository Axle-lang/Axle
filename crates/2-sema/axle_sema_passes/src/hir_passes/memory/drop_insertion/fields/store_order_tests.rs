//! The order a field store, the value it stores and the release of the value it
//! displaces run in, read off real front-end output.
//!
//! The release of a displaced owned buffer follows the store, and the release
//! frees a snapshot taken before it: the stored value is computed against a
//! field that still holds a live buffer, and a value that raises leaves it so.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use crate::tests;

const RING: &str = "class Ring {
    pub(file) cells : i64[];
    constructor(size : i64) { self.cells = new i64[size]; }
    fn enlarged(mut self, size : i64) : i64[] { return new i64[size]; }
    pub fn grow(mut self, size : i64) : void { self.cells = self.enlarged(size); }
}
fn main() : i32 {
    var ring : Ring = new Ring(4);
    ring.grow(8);
    return 0;
}
";

/// What a statement of the method's body is, for the order the test reads.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// `let snapshot = self.cells;`
    Snapshot(LocalId),
    /// `self.cells = <value>;`
    Store,
    /// `FreeArray(<local>)`
    Release(LocalId),
    Other,
}

fn method<'p>(program: &'p HirProgram, name: &str) -> &'p HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name.ends_with(name))
        .expect("the fixture declares the method")
}

fn step(stmt: &HirStmt) -> Step {
    match &stmt.kind {
        HirStmtKind::VariableDecl(decl)
            if matches!(
                decl.init.as_ref().map(|init| &init.kind),
                Some(HirExprKind::Field(_))
            ) =>
        {
            Step::Snapshot(decl.local)
        }
        HirStmtKind::Expression(expr)
            if matches!(
                &expr.kind,
                HirExprKind::Assign(assign) if matches!(assign.target, HirLValue::Field { .. })
            ) =>
        {
            Step::Store
        }
        HirStmtKind::FreeArray { ptr, .. } => match ptr.kind {
            HirExprKind::Local(local) => Step::Release(local),
            _ => Step::Other,
        },
        _ => Step::Other,
    }
}

fn steps(f: &HirFunction) -> Vec<Step> {
    let mut all: Vec<Step> = f.body.stmts.iter().map(step).collect();
    if let Some(result) = f.body.result.as_deref() {
        let tail = HirStmt::new(HirStmtKind::Expression(result.clone()), result.span);
        all.push(step(&tail));
    }
    all.retain(|s| *s != Step::Other);
    all
}

/// The method body holds exactly the snapshot, the store and the release of
/// that snapshot, in that order.
#[test]
fn test_store_order_snapshot_then_store_then_release_of_the_snapshot() {
    let program = tests::analyze_code_uninlined(RING);
    let ordered = steps(method(&program, "grow"));
    let [Step::Snapshot(taken), Step::Store, Step::Release(freed)] = ordered.as_slice() else {
        panic!("expected snapshot, store, release; found {ordered:?}");
    };
    assert_eq!(
        taken, freed,
        "the release frees what the snapshot took, not what the store placed"
    );
}

/// A visitor-free control: no `FreeArray` of the field itself survives in the
/// body, so the stored buffer cannot be released by the displaced value's free.
#[test]
fn test_store_order_no_release_names_the_field_itself() {
    struct Frees {
        of_field: usize,
    }
    impl HirVisit for Frees {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if matches!(
                &stmt.kind,
                HirStmtKind::FreeArray { ptr, .. } if matches!(ptr.kind, HirExprKind::Field(_))
            ) {
                self.of_field += 1;
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let program = tests::analyze_code_uninlined(RING);
    let mut frees = Frees { of_field: 0 };
    frees.visit_block(&method(&program, "grow").body);
    assert_eq!(frees.of_field, 0);
}

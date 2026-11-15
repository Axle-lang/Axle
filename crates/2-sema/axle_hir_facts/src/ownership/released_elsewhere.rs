//! The locals whose release a body performs somewhere other than their scope
//! exit, read off the source in **one walk**.
//!
//! # Pipeline role
//!
//! Three facts gate the same decision — *must this binding's scope exit stay
//! silent?* — and one walk reads all three, so they cannot disagree on a wrapper:
//!
//! * a `drop` written inside a `defer` or a `finally`: that body runs at every
//!   exit that leaves its frame, so no position in the statement order says
//!   where the `drop` takes effect;
//! * the operand of an `own ↔ Shared` transition (`ShareOwned`,
//!   `TryUnwrapShared`), whose lowering releases the storage itself;
//! * the receiver of a raw-index read (`inp.rawHandle()`): past that call the
//!   registry index is a number nothing in the HIR follows, so the scope cannot
//!   name its holder.
//!
//! # Entry / exit invariants
//!
//! Entry: any block, the callee table, and the set of callees that read a
//! handle's raw index. Exit: three sets of locals, each seen through the
//! transparent wrappers [`HirExpr::peel_transparent`] strips (`*&x` is the same
//! release). Pure: nothing is stamped.
//!
//! # Which way it errs
//!
//! Every answer withholds a scope-exit release outright, which costs a leak on
//! a path the other release does not run, never a second release.
//!
//! A handle whose index merely passes through an integer and is never stored
//! keeps its slot to the end of the program, where releasing it under a live
//! reader hands the same `i64` back twice — a double free — so the raw-index
//! verdict errs the same way.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirStmt, HirStmtKind, LocalId};

use super::retention::OwnershipFacts;

/// What one walk of a body found; see the module doc for each set.
#[derive(Debug, Default)]
pub struct ReleasedElsewhere {
    /// Released by a `drop` inside a `defer` or a `finally`.
    pub freed_by_deferred_body: HashSet<LocalId>,
    /// Consumed by an `own ↔ Shared` transition.
    pub consumed_by_transition: HashSet<LocalId>,
    /// Receivers of a raw-index read.
    pub index_escaped: HashSet<LocalId>,
}

impl ReleasedElsewhere {
    /// Walk `body` once. `raw_index_fns` holds the callees keyed off
    /// [`axle_hir::naming::HANDLE_RAW_INDEX_METHOD`]: the operation is named, not
    /// shaped, because it is defined by what it does to ownership and not by any
    /// signature.
    pub fn of_body(body: &HirBlock, facts: &OwnershipFacts, raw_index_fns: &HashSet<u32>) -> Self {
        let mut walk = BodyWalk {
            found: Self::default(),
            facts,
            raw_index_fns,
        };
        walk.visit_block(body);
        walk.found
    }
}

struct BodyWalk<'a> {
    found: ReleasedElsewhere,
    facts: &'a OwnershipFacts,
    raw_index_fns: &'a HashSet<u32>,
}

impl HirVisit for BodyWalk<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Defer(body) => self.collect_frees_in_stmt(body),
            HirStmtKind::TryCatch(tc) => {
                if let Some(finally_block) = &tc.finally_block {
                    self.collect_frees_in_block(finally_block);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr_post(&mut self, expr: &HirExpr) {
        let transition = match &expr.kind {
            HirExprKind::ShareOwned(inner) => Some(inner.as_ref()),
            HirExprKind::TryUnwrapShared(unwrap) => Some(unwrap.inner.as_ref()),
            _ => None,
        };
        if let Some(local) = transition.and_then(HirExpr::peel_to_local) {
            self.found.consumed_by_transition.insert(local);
        }
        self.note_raw_index_read(expr);
    }
}

impl BodyWalk<'_> {
    /// The receiver is the first argument. Only a local is recorded: a borrowed
    /// parameter is withheld already as caller-owned, and an `own` one reaches
    /// the walk through the entry binding the pass mints, a local like any other.
    fn note_raw_index_read(&mut self, expr: &HirExpr) {
        let HirExprKind::Call(call) = &expr.kind else {
            return;
        };
        let reads_the_index = self
            .facts
            .resolve(&call.target)
            .is_some_and(|callee| self.raw_index_fns.contains(&callee));
        if !reads_the_index {
            return;
        }
        if let Some(local) = call.args.first().and_then(HirExpr::peel_to_local) {
            self.found.index_escaped.insert(local);
        }
    }

    fn collect_frees_in_stmt(&mut self, stmt: &HirStmt) {
        let mut frees = FreedLocals::default();
        frees.visit_stmt(stmt);
        self.found.freed_by_deferred_body.extend(frees.freed);
    }

    fn collect_frees_in_block(&mut self, block: &HirBlock) {
        let mut frees = FreedLocals::default();
        frees.visit_block(block);
        self.found.freed_by_deferred_body.extend(frees.freed);
    }
}

/// Every local a `drop` names, anywhere under the node it is pointed at.
#[derive(Default)]
struct FreedLocals {
    freed: HashSet<LocalId>,
}

impl HirVisit for FreedLocals {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Free(operand) = &stmt.kind {
            if let Some(local) = operand.peel_to_local() {
                self.freed.insert(local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType,
        LocalId,
    };

    use std::collections::HashSet;

    use super::ReleasedElsewhere;
    use crate::ownership::retention::OwnershipFacts;
    use crate::test_support::analyze_code;

    /// The names of the locals of `probe` that a deferred body releases.
    fn freed_by_deferred(body: &str) -> Vec<String> {
        let source = format!(
            "fn probe() : void {{\n{body}\n}}\n\nfn main() : i32 {{ probe(); return 0; }}\n"
        );
        let program: HirProgram = analyze_code(&source).expect("the fixture must compile");
        let probe = program
            .functions
            .iter()
            .find(|f| f.name == "probe")
            .expect("`probe`");
        let facts = OwnershipFacts::build(&program);
        let found = ReleasedElsewhere::of_body(&probe.body, &facts, &HashSet::new());
        let freed = found.freed_by_deferred_body;
        let mut names: Vec<String> = probe
            .locals
            .iter()
            .filter(|l| freed.contains(&l.id))
            .map(|l| l.name.clone())
            .collect();
        names.sort();
        names
    }

    /// A deferred body is consumed by the pass that reads this fact, so no
    /// lowered program still holds one: the shape is staged by hand, and only the
    /// walk over it is under test.
    fn staged_free(local: u32) -> HirStmt {
        let operand = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(local)),
        );
        HirStmt::new(HirStmtKind::Free(operand), Span::dummy())
    }

    fn walk_staged(block: &HirBlock) -> ReleasedElsewhere {
        let program = analyze_code("fn main() : i32 { return 0; }").expect("fixture compiles");
        let facts = OwnershipFacts::build(&program);
        ReleasedElsewhere::of_body(block, &facts, &HashSet::new())
    }

    const DEFERRED_LOCAL: u32 = 7;
    const PLAIN_LOCAL: u32 = 8;

    #[test]
    fn test_drop_written_inside_a_defer_is_reported() {
        let deferred = HirStmt::new(
            HirStmtKind::Defer(Box::new(staged_free(DEFERRED_LOCAL))),
            Span::dummy(),
        );
        let block = HirBlock {
            stmts: vec![deferred, staged_free(PLAIN_LOCAL)],
            ..HirBlock::default()
        };
        let found = walk_staged(&block);
        assert!(found
            .freed_by_deferred_body
            .contains(&LocalId::new(DEFERRED_LOCAL)));
        assert!(!found
            .freed_by_deferred_body
            .contains(&LocalId::new(PLAIN_LOCAL)));
    }

    #[test]
    fn test_drop_outside_every_deferred_body_is_not_reported() {
        let names = freed_by_deferred(
            "let mut a : i32[] = new i32[20000];\n    a[0] = 1;\n    try { a[0] = 2; } finally { a[0] = 3; }\n    drop a;",
        );
        assert!(names.is_empty());
    }
}

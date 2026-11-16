//! A store into a flagged local: the displaced value is released behind the
//! flag, and the flag then states what the name holds.
//!
//! `a = V;` ends one value of `a` and starts the next. When the flag of `a` is
//! clear the old value is still this scope's, so the store releases it; when the
//! flag is set the callee that took it releases it, and the store must not.
//! Either way the name afterwards holds a value of its own, so the flag is
//! cleared — unless `V` is storage this body does not own, where the exit must
//! not release it and the flag is set instead.
//!
//! The old value is copied into a temp before the store and released from the
//! copy after it, so a `V` that reads `a` sees the value it displaces and a `V`
//! that raises leaves `a`, and the flag, as they were.
//!
//! Entry: the store as a statement or a block's tail, after the walk has stamped
//! its raising sites. Exit: the copy is in the statement list ahead of the
//! store, and the release and the flag update wait in `store_epilogue` for
//! whoever places the store.

use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirStmt};

use super::drop_flags::FlagState;
use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Order the release of the value `store` displaces, and the flag update,
    /// around the store when it assigns a flagged local.
    pub(in super::super) fn flagged_store(
        &mut self,
        store: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let HirExprKind::Assign(assign) = &store.kind else {
            return;
        };
        let HirLValue::Local(local) = &assign.target else {
            return;
        };
        let Some(flag) = self.drop_flags.flag_of(*local) else {
            return;
        };
        // A name that does not hold its release has nothing to guard or to
        // free; the flag is left alone rather than describing storage no exit
        // reads.
        if !self.releases.holds_release(&Backed::Local(*local)) {
            return;
        }
        if !self.stored_value_is_owned(&assign.value) {
            let foreign = self.flag_assignment(flag, FlagState::Set, span);
            self.store_epilogue.push(foreign);
            return;
        }
        let release = self.release_over_snapshot(*local, span, out);
        let release = self.guarded_by_drop_flag(*local, release, span);
        let clear = self.flag_assignment(flag, FlagState::Clear, span);
        self.store_epilogue.push(release);
        self.store_epilogue.push(clear);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};
    use axle_hir::{HirFunction, HirProgram, HirStmtKind};

    use super::*;
    use crate::tests;

    fn function<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
        program
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the fixture declares the function")
    }

    /// The flag assignments of a body, in order, as the literal each stores.
    #[derive(Default)]
    struct FlagWrites {
        values: Vec<bool>,
        guarded_releases: usize,
    }

    impl HirVisit for FlagWrites {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::Expression(expr) = &stmt.kind {
                if let HirExprKind::Assign(assign) = &expr.kind {
                    if let (HirLValue::Local(_), HirExprKind::BoolLiteral(value)) =
                        (&assign.target, &assign.value.kind)
                    {
                        self.values.push(*value);
                    }
                }
            }
            if let HirStmtKind::If(guard) = &stmt.kind {
                if matches!(guard.condition.kind, HirExprKind::Unary(_)) {
                    self.guarded_releases += 1;
                    return;
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }

    /// The displaced value is released behind the flag after the store, and the
    /// flag is cleared once the name holds the new value.
    #[test]
    fn test_flagged_store_releases_the_displaced_value_behind_the_flag_then_clears_it() {
        let program = tests::analyze_code_uninlined(
            "fn sink(own xs : i64[]) : void {}
fn caller(n : i64) : i64 {
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) { sink(a); }
    a = new i64[4];
    a[0] = 2;
    return 0;
}
",
        );
        let f = function(&program, "caller");
        let mut writes = FlagWrites::default();
        writes.visit_block(&f.body);
        assert_eq!(
            writes.values,
            vec![true, false],
            "set ahead of the move, cleared by the store"
        );
        assert!(
            writes.guarded_releases >= 2,
            "the displaced value and the final value each release behind the flag"
        );
    }

    /// A body that never moves its array stores without a flag: the displaced
    /// value is released by the ordinary reclaim.
    #[test]
    fn test_flagged_store_is_not_emitted_for_a_name_that_is_never_moved() {
        let program = tests::analyze_code_uninlined(
            "fn caller(n : i64) : i64 {
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    a = new i64[4];
    a[0] = 2;
    return a[0];
}
",
        );
        let f = function(&program, "caller");
        let mut writes = FlagWrites::default();
        writes.visit_block(&f.body);
        assert!(writes.values.is_empty());
        assert_eq!(writes.guarded_releases, 0);
    }
}

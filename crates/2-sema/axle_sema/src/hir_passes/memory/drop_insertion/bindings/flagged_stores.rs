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
//! A store of one flagged name into another (`b = a;`, a planned join) hands `b`
//! the value `a`'s flag answers for: the value `b` held is released, `b` stops
//! holding a release of its own and moves onto `a`'s backing, so from here on a
//! move of `b` sets the flag of that value. A `b` the declaration withheld has
//! no release to run and joins all the
//! same; where `a` did not end up flagged the store stays on the ordinary path,
//! which leaves `b` releasing nothing over a value it does not own.
//!
//! Entry: the store as a statement or a block's tail, after the walk has stamped
//! its raising sites. Exit: the copy is in the statement list ahead of the
//! store, and the release and the flag update wait in `store_epilogue` for
//! whoever places the store.

use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirStmt, LocalId};

use super::drop_flags::FlagState;
use crate::hir_passes::memory::drop_insertion::decision::facts::displaced_released_site;
use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::walk::site_decision::DisplacedStore;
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
        if let Some(source) = self.drop_flags.join_source(*local) {
            if self.flagged_join_store(*local, source, store, span, out) {
                return;
            }
        }
        let Some(flag) = self.flag_of(*local) else {
            return;
        };
        if self.value_is_shared(*local) {
            self.split_shared_value(*local, store, span, out);
            return;
        }
        // A name that does not hold its release has nothing to guard or to
        // free; the flag is left alone rather than describing storage no exit
        // reads.
        if !self.releases.holds_release(&Backed::Local(*local)) {
            self.file_displaced_left_by(store, *local);
            return;
        }
        if !self.stored_value_is_owned(&assign.value) {
            self.file_displaced_left_by(store, *local);
            let foreign = self.flag_assignment(flag, FlagState::Set, span);
            self.store_epilogue.push(foreign);
            return;
        }
        self.file_displaced_store(DisplacedStore::of(store), &displaced_released_site());
        let release = self.release_over_snapshot(*local, span, out);
        let release = self.guarded_by_drop_flag(*local, release, span);
        let clear = self.flag_assignment(flag, FlagState::Clear, span);
        self.store_epilogue.push(release);
        self.store_epilogue.push(clear);
    }
}

impl Walker<'_> {
    /// Carry out the planned join `target = source;`, and say whether it is
    /// settled: `false` leaves the store to the ordinary flagged-store path.
    fn flagged_join_store(
        &mut self,
        target: LocalId,
        source: LocalId,
        store: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> bool {
        if !self.holds_flagged_release(source) {
            return false;
        }
        if self.holds_flagged_release(target) {
            self.file_displaced_store(DisplacedStore::of(store), &displaced_released_site());
            let release = self.release_over_snapshot(target, span, out);
            let release = self.guarded_by_drop_flag(target, release, span);
            self.store_epilogue.push(release);
            self.withhold_moved(target);
        } else {
            self.file_displaced_left_by(store, target);
        }
        // The target now names the source's value, so it reads that value's
        // flag. It left a backing withheld above, or one the declaration
        // withheld: no release passes to anybody.
        let _ = self
            .releases
            .repoint(Backed::Local(target), Backed::Local(source));
        true
    }

    /// `true` when `local` carries a flag and the release that flag guards.
    fn holds_flagged_release(&self, local: LocalId) -> bool {
        self.flag_of(local).is_some() && self.releases.holds_release(&Backed::Local(local))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};
    use axle_hir::{naming, HirFunction, HirProgram, HirStmtKind};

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
        /// The flag each `flag = true;` writes, in order.
        set: Vec<LocalId>,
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
                        if *value {
                            self.set.extend(assign.target.as_local());
                        }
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

    /// A statement that moves the name into a callee and stores the callee's
    /// handed-over result back into it is ordered by the statement: the flag is
    /// set ahead of the call, so the displaced value is not released twice, and
    /// cleared by the store, so the exit releases the value the name now holds.
    #[test]
    fn test_flagged_store_of_a_name_the_same_statement_moves_sets_then_clears_the_flag() {
        let program = tests::analyze_code_uninlined(
            "fn sink(own xs : i64[]) : void {}
fn grow(own xs : i64[]) : i64[] {
    let mut ys : i64[] = new i64[8];
    ys[0] = xs[0];
    return ys;
}
fn caller(n : i64) : i64 {
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) { sink(a); } else { a = grow(a); }
    return 0;
}
",
        );
        let f = function(&program, "caller");
        let mut writes = FlagWrites::default();
        writes.visit_block(&f.body);
        assert_eq!(
            writes.values,
            vec![true, true, false],
            "set ahead of each move, cleared by the store"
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

    /// The `sink` callee and the writes a body makes to its flags.
    const SINK: &str = "fn sink(own xs : i64[]) : void {}
";

    fn flag_writes(body: &str) -> FlagWrites {
        let source = format!("{SINK}fn caller(n : i64) : i64 {{\n{body}\n}}\n");
        let program = tests::analyze_code_uninlined(&source);
        let mut writes = FlagWrites::default();
        writes.visit_block(&function(&program, "caller").body);
        writes
    }

    /// `b = a;` hands `b` the flag of `a`: the move of `b` sets it, and the
    /// value `b` held is released behind the flag of its own.
    #[test]
    fn test_flagged_store_join_marks_the_source_flag_through_the_target() {
        let writes = flag_writes(
            "    let mut b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    b = a;
    if (n > 0) { sink(b); }
    return 0;",
        );
        assert_eq!(writes.values, vec![true], "only the move marks a flag");
        assert!(
            writes.guarded_releases >= 2,
            "the displaced value and the shared value each release behind a flag"
        );
    }

    /// After `b = a;` the name `b` reaches `a`'s value, so the move of `b` sets
    /// the flag `a` was declared with: the one that guards the release of the
    /// shared value. Setting `b`'s own flag would let that release run over a
    /// value the callee took.
    #[test]
    fn test_flagged_store_join_moves_the_target_onto_the_source_value() {
        let source = format!(
            "{SINK}fn caller(n : i64) : i64 {{
    let mut b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    b = a;
    if (n > 0) {{ sink(b); }}
    return 0;
}}
"
        );
        let program = tests::analyze_code_uninlined(&source);
        let f = function(&program, "caller");
        let a = f
            .locals
            .iter()
            .find(|local| local.name == "a")
            .expect("the fixture declares `a`");
        let mut writes = FlagWrites::default();
        writes.visit_block(&f.body);
        let [set] = writes.set[..] else {
            panic!("one move, one flag set: {:?}", writes.set);
        };
        let set_name = f
            .locals
            .iter()
            .find(|local| local.id == set)
            .map(|l| &l.name);
        assert_eq!(set_name, Some(&naming::moved_flag_temp(a.id)));
    }

    /// A store inside a branch joins the names on some paths only: no flag
    /// follows that, so the pair is left unflagged.
    #[test]
    fn test_flagged_store_join_is_withheld_for_a_store_in_a_branch() {
        let writes = flag_writes(
            "    let mut b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    if (n > 1) { b = a; }
    if (n > 0) { sink(b); }
    return 0;",
        );
        assert!(writes.values.is_empty());
        assert_eq!(writes.guarded_releases, 0);
    }

    /// A target stored into twice would release, at its second store, a value
    /// the source still names.
    #[test]
    fn test_flagged_store_join_is_withheld_for_a_target_stored_twice() {
        let writes = flag_writes(
            "    let mut b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    let c : i64[] = new i64[4];
    b = a;
    b = c;
    if (n > 0) { sink(b); }
    return 0;",
        );
        assert!(writes.values.is_empty());
        assert_eq!(writes.guarded_releases, 0);
    }
}

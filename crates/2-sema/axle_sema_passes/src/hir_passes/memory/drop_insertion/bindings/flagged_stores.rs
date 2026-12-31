//! A store into a flagged local: the displaced value is released behind the
//! flag, and the flag then states what the name holds.
//!
//! `a = V;` ends one value of `a` and starts the next. When the flag of `a` is
//! clear the old value is still this scope's, so the store releases it; when the
//! flag is set the callee that took it releases it, and the store must not.
//! That holds whoever owns `V`. Afterwards the name holds a value of its own, so
//! the flag is cleared — unless `V` is storage this body does not own, where the
//! exit must not release it and the flag is set instead, or a choice of the two,
//! whose branch says which (`bindings::partly_owned_choice`). A `V` that may be the
//! old value itself (it reads `a`) leaves the old value unreleased, since the
//! release would free what the name now holds. A store under a name that is still read
//! and lies inside the old value (`let n = p.node; p = V; n.v`) splits the value as one
//! more name on it would (`bindings::split_store`), and leaves it unreleased where the
//! split cannot follow, or where an owner took a part of it (`h.node = p.node; p = V;`).
//!
//! The old value is copied into a temp before the store and released from the
//! copy after it, so a `V` that reads `a` sees the value it displaces and a `V`
//! that raises leaves `a`, and the flag, as they were.
//!
//! A store of one flagged name into another (`b = a;`, a planned join) hands `b`
//! the value `a`'s flag answers for: the value `b` held is released, `b` stops
//! holding a release of its own and moves onto `a`'s backing, so from here on a
//! move of `b` sets the flag of that value. A `b` the declaration withheld has
//! no release to run and joins all the same; where `a` did not end up flagged the store stays on the ordinary path,
//! which leaves `b` releasing nothing over a value it does not own.
//!
//! A join passes no release on. A planned join's target is the owner of a flag
//! candidate, and every candidate's declaration ends holding a flagged release
//! or withheld: so at the store it holds the flagged release, which the store
//! withholds, or nothing. The ledger moving a release to a name still on the
//! old value would be a release no scope registered, and is an internal error.
//!
//! Entry: the store as a statement or a block's tail, after the walk has stamped
//! its raising sites. Exit: the copy is in the statement list ahead of the
//! store, and the release and the flag update wait in `store_epilogue` for
//! whoever places the store.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::LeakReason;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::HirStmt;

use super::drop_flags::FlagState;
use super::read_past_store::PartHolder;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::decision::facts::{
    displaced_leaked_site, displaced_released_site,
};
use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::walk::site_decision::DisplacedStore;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;
use crate::hir_passes::memory::drop_insertion::PASS_NAME;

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
        if let Some(own) = self.parting_flag(*local) {
            self.part_from_the_value(*local, own, store, span, out);
            return;
        }
        let part_held_by = self.read_past_stores.get(&store.id).copied();
        if self.value_is_shared(*local) {
            match part_held_by {
                Some(PartHolder::AnOwner) => self.abandon_shared_value(*local, store),
                Some(PartHolder::AName) | None => {
                    self.split_shared_value(*local, store, span, out);
                }
            }
            return;
        }
        // A name that does not hold its release has nothing to guard or to
        // free; the flag is left alone rather than describing storage no exit
        // reads.
        if !self.releases.holds_release(&Backed::Local(*local)) {
            self.file_displaced_left_by(store, *local);
            return;
        }
        if part_held_by == Some(PartHolder::AName) && self.can_split_the_value_of(*local) {
            self.split_shared_value(*local, store, span, out);
            return;
        }
        if !self.stored_value_is_owned(&assign.value) {
            if self.new_value_is_distinct_from(&assign.value, *local) {
                self.release_displaced_behind_the_flag(*local, store, span, out);
            } else {
                self.file_left_to_its_other_names(store);
            }
            let state = match self.flag_follows_the_branch(flag, span) {
                Some(follows) => follows,
                None => self.flag_assignment(flag, FlagState::Set, span),
            };
            self.store_epilogue.push(state);
            return;
        }
        self.release_displaced_behind_the_flag(*local, store, span, out);
        let clear = self.flag_assignment(flag, FlagState::Clear, span);
        self.store_epilogue.push(clear);
    }

    /// File `store` as releasing the value `local` held, and owe that release
    /// right after the store, from a copy taken ahead of it and behind the flag
    /// that says whether the value was still this scope's. A value somebody holds a
    /// part of is left unreleased.
    fn release_displaced_behind_the_flag(
        &mut self,
        local: LocalId,
        store: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        if self.displaces_what_is_read_past(store.id) {
            self.file_left_to_its_other_names(store);
            return;
        }
        self.file_displaced_store(DisplacedStore::of(store), &displaced_released_site());
        let release = self.release_over_snapshot(local, span, out);
        let release = self.guarded_by_drop_flag(local, release, span);
        self.store_epilogue.push(release);
    }

    /// Whether somebody holds a part of the value `store` displaces
    /// (`bindings::read_past_store`), so nobody may release it here.
    #[must_use = "a value still held must not be released"]
    pub(in super::super) fn displaces_what_is_read_past(&self, store: HirNodeId) -> bool {
        self.read_past_stores.contains_key(&store)
    }

    /// `store` into `local` leaves a value other names reach and an owner took a part
    /// of. No name may release it, and the new value shares its fate.
    fn abandon_shared_value(&mut self, local: LocalId, store: &HirExpr) {
        self.file_left_to_its_other_names(store);
        self.withhold_moved(local);
    }

    /// File that nobody releases what `store` displaces: another name still reaches it,
    /// or a part of it.
    pub(super) fn file_left_to_its_other_names(&mut self, store: &HirExpr) {
        let shared = displaced_leaked_site(LeakReason::DisplacedValueShared);
        self.file_displaced_store(DisplacedStore::of(store), &shared);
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
        match self.holds_flagged_release(target) {
            // `let c = target;` still reads the value, so it outlives the store.
            true if self.value_is_shared(target) => {
                self.leave_shared_value(target, store, span, out);
            }
            true => {
                self.release_displaced_behind_the_flag(target, store, span, out);
                self.withhold_moved(target);
            }
            false => self.file_displaced_left_by(store, target),
        }
        // The target now names the source's value, so it reads that value's
        // flag. It left a backing withheld above, or one the declaration
        // withheld: no release passes to anybody.
        let moved = self
            .releases
            .repoint(Backed::Local(target), Backed::Local(source));
        if moved.successor.is_some() {
            self.errors.push(SemanticError::lowering_invariant_broken(
                PASS_NAME,
                "a planned join passed the target's release to another name",
                span,
            ));
        }
        true
    }

    /// `true` when `local` carries a flag and the release that flag guards.
    fn holds_flagged_release(&self, local: LocalId) -> bool {
        self.flag_of(local).is_some() && self.releases.holds_release(&Backed::Local(local))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::naming;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirAssignExpr;
    use axle_hir::stmt::HirStmtKind;
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

    use axle_sema_ownership::ledger::Origin;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;
    use crate::hir_passes::memory::drop_insertion::test_support::{
        local_operand, owned_buffer, with_walker,
    };
    use crate::tests;
    use crate::tests::user_fn;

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
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) { sink(own a); }
    a = new i64[4];
    a[0] = 2;
    return 0;
}
",
        );
        let f = user_fn(&program, "caller");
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
    var ys : i64[] = new i64[8];
    ys[0] = xs[0];
    return ys;
}
fn caller(n : i64) : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) { sink(own a); } else { a = grow(own a); }
    return 0;
}
",
        );
        let f = user_fn(&program, "caller");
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
    var a : i64[] = new i64[4];
    a[0] = 1;
    a = new i64[4];
    a[0] = 2;
    return a[0];
}
",
        );
        let f = user_fn(&program, "caller");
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
        writes.visit_block(&user_fn(&program, "caller").body);
        writes
    }

    /// `b = a;` hands `b` the flag of `a`: the move of `b` sets it, and the
    /// value `b` held is released behind the flag of its own.
    #[test]
    fn test_flagged_store_join_marks_the_source_flag_through_the_target() {
        let writes = flag_writes(
            "    var b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    b = a;
    if (n > 0) { sink(own b); }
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
    var b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    b = a;
    if (n > 0) {{ sink(own b); }}
    return 0;
}}
"
        );
        let program = tests::analyze_code_uninlined(&source);
        let f = user_fn(&program, "caller");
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

    /// `let c = b;` still reads the value `b = a;` displaces, so nothing is
    /// released right after the store, and each value is released once, at the
    /// exit.
    #[test]
    fn test_flagged_store_join_leaves_the_displaced_value_to_the_alias_that_reads_it() {
        let source = format!(
            "{SINK}fn caller(n : i64) : i64 {{
    let a : i64[] = new i64[4];
    var b : i64[] = new i64[4];
    let c : i64[] = b;
    b = a;
    if (n > 0) {{ sink(own a); }}
    return c[0];
}}
"
        );
        let program = tests::analyze_code_uninlined(&source);
        let f = user_fn(&program, "caller");
        let stores_a_name = |stmt: &HirStmt| {
            matches!(&stmt.kind, HirStmtKind::Expression(expr)
                if matches!(&expr.kind, HirExprKind::Assign(assign)
                    if matches!(assign.value.kind, HirExprKind::Local(_))))
        };
        let is_a_guard = |stmt: &HirStmt| {
            matches!(&stmt.kind, HirStmtKind::If(guard)
                if matches!(guard.condition.kind, HirExprKind::Unary(_)))
        };
        let store = f.body.stmts.iter().position(stores_a_name);
        let after = store.map(|at| &f.body.stmts[at + 1]);
        assert!(after.is_some_and(|stmt| !is_a_guard(stmt)), "{after:?}");

        let mut writes = FlagWrites::default();
        writes.visit_block(&f.body);
        assert_eq!(writes.guarded_releases, 2, "one release per value");
    }

    /// A store inside a branch joins the names on some paths only: no flag
    /// follows that, so the pair is left unflagged.
    #[test]
    fn test_flagged_store_join_is_withheld_for_a_store_in_a_branch() {
        let writes = flag_writes(
            "    var b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    if (n > 1) { b = a; }
    if (n > 0) { sink(own b); }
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
            "    var b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    let c : i64[] = new i64[4];
    b = a;
    b = c;
    if (n > 0) { sink(own b); }
    return 0;",
        );
        assert!(writes.values.is_empty());
        assert_eq!(writes.guarded_releases, 0);
    }

    /// The shapes that reach a planned join, from a front-end body: the target
    /// joined right after its declaration, after a write through it and moved
    /// on two branches, as an object, and in a machine. Each analyses
    /// without the internal error a release passed on by the join raises.
    #[test]
    fn test_flagged_join_store_passes_no_release_on_in_any_planned_join_shape() {
        let shapes = [
            "fn sink(own xs : i64[]) : void {}
fn caller(n : i64) : i64 {
    var b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    b = a;
    if (n > 0) { sink(own b); }
    return 0;
}
",
            "fn sink(own xs : i64[]) : void {}
fn caller(n : i64) : i64 {
    var b : i64[] = new i64[4];
    b[0] = 3;
    let a : i64[] = new i64[4];
    b = a;
    if (n > 0) { sink(own b); } else if (n < 0) { sink(own b); }
    return 0;
}
",
            "class Node {
    v : i64;
    Node(v : i64) { self.v = v; }
}
fn sink(own n : Node) : void {}
fn caller(n : i64) : i64 {
    var b : Node = new Node(1);
    let a : Node = new Node(2);
    b = a;
    if (n > 0) { sink(own b); }
    return 0;
}
",
            "fn sink(own xs : i64[]) : void {}
fn caller(n : i64) : i64 {
    var b : i64[] = new i64[4];
    let a : i64[] = new i64[4];
    sleep(1);
    b = a;
    if (n > 0) { sink(own b); }
    return 0;
}
",
        ];
        for source in shapes {
            let (_, errors) = tests::analyze_code_recovering(source);
            assert!(errors.is_empty(), "{source}\n{errors:?}");
        }
    }

    /// The slots the forced-state cases name.
    const TARGET: LocalId = LocalId::new(0);
    const SECOND: LocalId = LocalId::new(1);
    const SOURCE: LocalId = LocalId::new(2);
    const FLAG: LocalId = LocalId::new(3);

    /// `target = source;`, the store of a planned join.
    fn join_store() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(200),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(TARGET),
                value: Box::new(local_operand(SOURCE)),
            }),
        )
    }

    /// `source` holds a flagged release; `target` holds an unflagged one, which
    /// `SECOND` still reaches when `target_holds` — the state no candidate's
    /// declaration leaves.
    fn join_with(target_holds: bool) -> Vec<SemanticError> {
        with_walker(|w| {
            w.exits.open().expect("a serial is available");
            let (target, source) = (Backed::Local(TARGET), Backed::Local(SOURCE));
            let value = w.releases.declare(source);
            w.releases.originate(source, Origin::Acquired);
            assert!(w.releases.claim(source, ReleasePlan::ByType).is_granted());
            w.drop_flags.enrol(value, FLAG);
            w.releases.originate(target, Origin::Acquired);
            if target_holds {
                assert!(w.releases.claim(target, ReleasePlan::ByType).is_granted());
            }
            let displaced = w.releases.alias(Backed::Local(SECOND), target);
            w.honour(displaced);
            for local in [TARGET, SECOND, SOURCE] {
                w.local_tys.insert(local, owned_buffer());
            }
            let mut out = Vec::new();
            let settled =
                w.flagged_join_store(TARGET, SOURCE, &join_store(), Span::new(0, 1), &mut out);
            assert!(settled, "a flagged source settles the join");
        })
    }

    /// A target holding a release no flag guards, with a second name on its
    /// value, would hand that name a release no scope registered: the join
    /// reports it rather than emitting a release nothing runs.
    #[test]
    fn test_flagged_join_store_reports_a_release_passed_to_another_name() {
        let errors = join_with(true);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].to_string().contains("planned join"), "{errors:?}");
    }

    /// Control: a target holding nothing passes nothing on.
    #[test]
    fn test_flagged_join_store_reports_nothing_for_a_target_holding_no_release() {
        let errors = join_with(false);
        assert!(errors.is_empty(), "{errors:?}");
    }
}

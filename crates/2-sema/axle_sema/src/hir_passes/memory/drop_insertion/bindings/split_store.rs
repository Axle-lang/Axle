//! A store into one name of a flagged value that other names still reach.
//!
//! `let b = a; … a = V;` leaves the value `a` held with `b`, and gives `a` a
//! value of its own. Releasing the old value at the store would free what `b`
//! still reads; leaving its release with `a` would free `V` on the paths that
//! moved the old one. So the store splits the value in two, each with its own
//! flag:
//!
//! ```text
//! let old = a;                       // ahead of the store, on a's backing
//! let new_flag = false;              // the flag of the value a starts
//! a = V;
//! if (!new_flag) { release(a); }     // every exit after the store
//! if (!old_flag) { release(old); }   // the old value, under the flag it had
//! ```
//!
//! The name that holds the release hands it to the snapshot, filed on the same
//! backing and registered in the name's own block, so a later move of `b` sets
//! the flag that guards it. The name then moves to a fresh backing, which the
//! store files and flags when `V` is storage this body owns and leaves unfiled
//! when it is not. An exit emitted before the store read the old flag over
//! `a`; one emitted after it reads the new one.
//!
//! Only a store the candidate scan admitted reaches here: a statement of the
//! owner's own block, into a name stored once (`bindings::flag_candidates`). A
//! store the walk does not find in the name's own block withholds the old
//! value and files nothing for the new one: both leak, neither is released
//! twice.
//!
//! Entry: the store, after the walk stamped its raising sites with the name
//! still on the old value. Exit: the snapshot and the new flag are declared in
//! the statement list ahead of the store, and the ledger and the scope stack
//! agree on who releases each value.

use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirStmt, LocalId, NodeBuilder};

use axle_sema_kernel::ownership::decide::LeakReason;

use crate::hir_passes::memory::drop_insertion::decision::facts::{
    displaced_handed_on_site, displaced_leaked_site,
};
use crate::hir_passes::memory::drop_insertion::ledger::rearm::{
    RearmSite, RearmedName, StoreReach,
};
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan};
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;
use crate::hir_passes::memory::drop_insertion::walk::site_decision::DisplacedStore;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// Whether the release of the displaced value reached the snapshot.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SnapshotHandover {
    /// The snapshot holds the release, registered in the name's block.
    Filed,
    /// Nothing was handed: the value's shape or the name's type is unknown,
    /// or the backing refused the snapshot's claim.
    Refused,
}

impl Walker<'_> {
    /// `true` when a name other than `local` reaches the value `local` holds.
    pub(in super::super) fn value_is_shared(&self, local: LocalId) -> bool {
        let name = Backed::Local(local);
        self.releases
            .names_reaching(&name)
            .iter()
            .any(|other| *other != name)
    }

    /// Split the value the store `store` into `target` displaces, as the
    /// module documentation lays out.
    pub(in super::super) fn split_shared_value(
        &mut self,
        target: LocalId,
        store: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let HirExprKind::Assign(assign) = &store.kind else {
            return;
        };
        let name = Backed::Local(target);
        let Some(site) = self.rearm_site(target, StoreReach::DeclaringBlock) else {
            self.file_displaced_store(
                DisplacedStore::of(store),
                &displaced_leaked_site(LeakReason::DisplacedStoreUnplaced),
            );
            self.withhold_moved(target);
            self.releases.rebind(name);
            return;
        };
        match self.releases.holds_release(&name) {
            true => match self.hand_release_to_snapshot(target, site, span, out) {
                SnapshotHandover::Filed => self
                    .file_displaced_store(DisplacedStore::of(store), &displaced_handed_on_site()),
                SnapshotHandover::Refused => {
                    self.file_displaced_store(
                        DisplacedStore::of(store),
                        &displaced_leaked_site(LeakReason::DisplacedOwnerUnproven),
                    );
                    self.withhold_moved(target);
                }
            },
            false => self.file_displaced_left_by(store, target),
        }
        if !self.stored_value_is_owned(&assign.value) {
            self.releases.rebind(name);
            return;
        }
        let stored = RearmedName::StoredName {
            target,
            value: &assign.value,
        };
        self.rearm(site, stored, ReleasePlan::ByType);
        if self.releases.holds_release(&name) {
            let _ = self.declare_flag_of(target, span, out);
        }
    }

    /// Hand the release `target` holds to a snapshot of its value, declared
    /// in `out` ahead of the store and filed on the same backing in the block
    /// `site` proved. `target` still reaches the backing on return, holding
    /// nothing; the caller moves it off.
    fn hand_release_to_snapshot(
        &mut self,
        target: LocalId,
        site: RearmSite,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> SnapshotHandover {
        let name = Backed::Local(target);
        let plan = self.releases.plan(&name).cloned();
        let ty = self.local_tys.get(&target).cloned();
        let (Some(plan), Some(ty)) = (plan, ty) else {
            return SnapshotHandover::Refused;
        };
        let held = self.build_expr(span, ty, HirExprKind::Local(target));
        let snapshot = self.snapshot_into_temp(held, span, out);
        let displaced = self.releases.alias(Backed::Local(snapshot), name);
        self.honour(displaced);
        self.releases.withdraw(&name);
        self.drop_scope_entry(target);
        let paths = ExitPaths::EveryExit;
        self.rearm(site, RearmedName::Snapshot { snapshot, paths }, plan);
        match self.releases.holds_release(&Backed::Local(snapshot)) {
            true => SnapshotHandover::Filed,
            false => SnapshotHandover::Refused,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};
    use axle_hir::{HirFunction, HirLValue, HirStmtKind};

    use super::*;
    use crate::tests;

    /// What a split leaves in a body: the flags in declaration order, the flag
    /// each move sets, and each guarded release with the flag it reads and the
    /// local it frees.
    #[derive(Default)]
    struct Split {
        flags: Vec<LocalId>,
        set: Vec<LocalId>,
        guarded: Vec<(LocalId, LocalId)>,
    }

    fn released_local(stmt: &HirStmt) -> Option<LocalId> {
        let ptr = match &stmt.kind {
            HirStmtKind::FreeArray { ptr, .. } | HirStmtKind::DropArray { ptr, .. } => ptr,
            _ => return None,
        };
        ptr.peel_to_local()
    }

    fn guard_flag(condition: &HirExpr) -> Option<LocalId> {
        let HirExprKind::Unary(not) = &condition.kind else {
            return None;
        };
        not.operand.peel_to_local()
    }

    impl HirVisit for Split {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            match &stmt.kind {
                HirStmtKind::VariableDecl(decl) if decl.name.starts_with("__moved$") => {
                    self.flags.push(decl.local);
                }
                HirStmtKind::Expression(expr) => {
                    if let HirExprKind::Assign(assign) = &expr.kind {
                        let sets = matches!(assign.value.kind, HirExprKind::BoolLiteral(true));
                        if let (HirLValue::Local(flag), true) = (&assign.target, sets) {
                            self.set.push(*flag);
                        }
                    }
                }
                HirStmtKind::If(guard) => {
                    let release = match guard.then_block.stmts.as_slice() {
                        [only] => released_local(only),
                        _ => None,
                    };
                    if let (Some(flag), Some(freed)) = (guard_flag(&guard.condition), release) {
                        self.guarded.push((flag, freed));
                        return;
                    }
                }
                _ => {}
            }
            walk_hir_stmt(self, stmt);
        }
    }

    fn local_named(f: &HirFunction, name: &str) -> LocalId {
        f.locals
            .iter()
            .find(|local| local.name == name)
            .map(|local| local.id)
            .expect("the fixture declares the local")
    }

    /// `let b = a; … a = new ..;`: the move of `b` sets the flag the old value
    /// was declared with, the old value is released from a snapshot behind that
    /// flag, and `a` is released behind a second flag the store declared.
    #[test]
    fn test_split_store_keeps_the_old_flag_for_the_old_value_and_flags_the_new_one() {
        let program = tests::analyze_code_uninlined(
            "fn sink(own xs : i64[]) : void {}
fn caller(n : i64) : i64 {
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) { sink(b); }
    a = new i64[2];
    a[0] = 2;
    return 0;
}
",
        );
        let f = program
            .functions
            .iter()
            .find(|f| f.name == "caller")
            .expect("the fixture declares `caller`");
        let mut split = Split::default();
        split.visit_block(&f.body);
        let [old_flag, new_flag] = split.flags[..] else {
            panic!("one flag per value: {:?}", split.flags);
        };
        assert_eq!(
            split.set,
            vec![old_flag],
            "the move of `b` sets the old flag"
        );
        let a = local_named(f, "a");
        let at_the_exit: Vec<LocalId> = split
            .guarded
            .iter()
            .filter(|(flag, _)| *flag == old_flag)
            .map(|(_, freed)| *freed)
            .collect();
        assert!(
            at_the_exit.iter().any(|freed| *freed != a),
            "the old value is released from its snapshot: {:?}",
            split.guarded
        );
        assert!(
            split.guarded.contains(&(new_flag, a)),
            "the stored value is released behind the new flag: {:?}",
            split.guarded
        );
    }
}

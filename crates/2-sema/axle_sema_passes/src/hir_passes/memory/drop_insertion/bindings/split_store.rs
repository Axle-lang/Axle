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
//! owner's own block (`bindings::flag_candidates`). A store the walk does not
//! find in the name's own block withholds the old value and files nothing for
//! the new one: both leak, neither is released twice.
//!
//! A member stored into where the split cannot follow — under a branch, in a
//! loop — **parts** from the value instead. No walk position says which value
//! such a name holds at a later exit, so the release of the shared value is
//! handed, at the owner's declaration, to a hidden name that never leaves it,
//! and the member declares a flag of its own, set until a store gives it a
//! value of its own:
//!
//! ```text
//! let a = new T();  let __moved$a = false;  let held = a;  let __moved$a2 = true;
//! let b = a;
//! if (c) {
//!     let old = a;  a = new T();
//!     if (!__moved$a2) { release(old); }  __moved$a2 = false;
//! }
//! if (!__moved$a2) { release(a); }       // every exit after the store
//! if (!__moved$a)  { release(held); }    // the shared value, under its flag
//! ```
//!
//! The own flag is clear exactly when the member holds a value of its own:
//! its stores clear it, and the guarded release at each store frees what an
//! earlier store gave it. Where the member leaves, which value leaves is a
//! fact of the path, so the mark there reads the own flag to choose:
//!
//! ```text
//! if (!__moved$a2) { __moved$a2 = true; } else { __moved$a = true; }
//! eat(a);
//! ```
//!
//! No exit value names storage of the set and no exit's releases run before
//! the departure's mark (the scan's proof), so every release reads the flag
//! of the value it frees.
//!
//! A machine parts a member even when the split could serve it: a
//! cancel's teardown names one frame slot per value, and the split moves the
//! old value's release from the name's slot to the snapshot's at the store,
//! while parting hands it to the hidden name at the declaration.
//!
//! Entry: the store, after the walk stamped its raising sites with the name
//! still on the old value. Exit: the snapshot and the new flag are declared in
//! the statement list ahead of the store, and the ledger and the scope stack
//! agree on who releases each value.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::LeakReason;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::HirStmt;

use super::drop_flags::FlagState;
use super::owner_set::OwnerSet;
use crate::hir_passes::memory::drop_insertion::decision::facts::{
    displaced_handed_on_site, displaced_leaked_site, displaced_released_site,
};
use crate::hir_passes::memory::drop_insertion::ledger::rearm::{
    RearmSite, RearmedName, StoreReach,
};
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan};
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;
use crate::hir_passes::memory::drop_insertion::walk::site_decision::DisplacedStore;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// The members of the planned sets that part from their set's value, and the
/// flag each declared for the values of its own.
#[derive(Debug, Default)]
pub(in super::super) struct PartedMembers {
    /// Each parted member, with the owner of its set.
    owners: HashMap<LocalId, LocalId>,
    /// The flag each parted member declared: clear exactly when the name holds
    /// a value of its own.
    own_flags: HashMap<LocalId, LocalId>,
    /// The flag of the shared value, per parted member: the one the member
    /// reached at its declaration.
    shared_flags: HashMap<LocalId, LocalId>,
}

/// What a departure through a name sets, written where the value leaves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum DepartureMark {
    /// `flag = true;`: the name reaches one value, whose flag this is.
    Flag(LocalId),
    /// `if (!own) { own = true; } else { shared = true; }`: the name parts
    /// from its set's value, and which of the two it holds when it leaves is a
    /// fact of the path ([`Walker::value_selected_mark`]).
    ValueSelected { own: LocalId, shared: LocalId },
}

impl PartedMembers {
    /// The parted members of `sets`.
    pub(in super::super) fn of(sets: &[OwnerSet]) -> Self {
        let owners = sets
            .iter()
            .flat_map(|set| set.parted.iter().map(|member| (*member, set.owner)))
            .collect();
        Self {
            owners,
            own_flags: HashMap::new(),
            shared_flags: HashMap::new(),
        }
    }

    /// The mark a departure of `local` sets when `local` parts from its set's
    /// value.
    ///
    /// The own flag is clear exactly when the member holds a value of its own
    /// that has not left: a store clears it, a departure sets it, and the flow
    /// check (E0501, E0505) refuses a read of the member between a departure
    /// and the next store. So at a departure a clear own flag means the
    /// member's own value leaves, and a set one that the shared value does.
    /// A hole in that check would let a departure read a member that holds
    /// nothing: the mark would then set the shared flag, and the shared value
    /// would leak.
    fn departure_mark_of(&self, local: LocalId) -> Option<DepartureMark> {
        let own = self.own_flags.get(&local)?;
        let shared = self.shared_flags.get(&local)?;
        Some(DepartureMark::ValueSelected {
            own: *own,
            shared: *shared,
        })
    }

    /// `true` when `local` parts from its set's value.
    pub(in super::super) fn contains(&self, local: LocalId) -> bool {
        self.owners.contains_key(&local)
    }

    /// `true` when a member of `owner`'s set parts from the value, so the
    /// value's release goes to a name that never leaves it.
    fn held_apart_by(&self, owner: LocalId) -> bool {
        self.owners.values().any(|of| *of == owner)
    }
}

/// Whether the release of the displaced value reached the snapshot.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum SnapshotHandover {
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

    /// Whether a store into `target`, met here, may hand the old value to a snapshot:
    /// it runs on every path to the exit that would release it, and no cancel tears
    /// the frame down by its slots.
    pub(in super::super) fn can_split_the_value_of(&self, target: LocalId) -> bool {
        let site = self.rearm_site(target, StoreReach::DeclaringBlock);
        site.is_some() && !self.machine.is_machine()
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
        let Some(site) = self.leave_shared_value(target, store, span, out) else {
            self.releases.rebind(name);
            return;
        };
        if !self.stored_value_is_owned(&assign.value) {
            self.releases.rebind(name);
            return;
        }
        let stored = RearmedName::StoredName {
            target,
            value: &assign.value,
        };
        self.rearm(site, stored, ReleasePlan::ByType);
        if self.releases.holds_release(&name)
            && self
                .declare_flag_of(target, FlagState::Clear, span, out)
                .is_none()
        {
            self.withhold_moved(target);
        }
    }

    /// Leave the value `store` displaces to the names that still read it: a
    /// snapshot takes its release over, due where `target` was declared, and
    /// `target` holds none.
    ///
    /// Answers the place the release was filed at. `None` when `target`'s own
    /// block is not the one being walked: the value then leaks.
    pub(in super::super) fn leave_shared_value(
        &mut self,
        target: LocalId,
        store: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> Option<RearmSite> {
        let Some(site) = self.rearm_site(target, StoreReach::DeclaringBlock) else {
            self.file_displaced_store(
                DisplacedStore::of(store),
                &displaced_leaked_site(LeakReason::DisplacedStoreUnplaced),
            );
            self.withhold_moved(target);
            return None;
        };
        match self.releases.holds_release(&Backed::Local(target)) {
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
        Some(site)
    }

    /// Settle what a parted set owes at the declaration of `local`, once its
    /// flag is settled: the owner hands the value's release to a name that
    /// never leaves it, and a parted member declares its own flag, set.
    pub(in super::super) fn settle_parting(
        &mut self,
        local: LocalId,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        if self.flag_of(local).is_none() {
            return;
        }
        if self.drop_flags.parted().held_apart_by(local) {
            let handover = match self.rearm_site(local, StoreReach::DeclaringBlock) {
                Some(site) => self.hand_release_to_snapshot(local, site, span, out),
                None => SnapshotHandover::Refused,
            };
            if handover == SnapshotHandover::Refused {
                self.withhold_moved(local);
                return;
            }
        }
        if self.drop_flags.parted().contains(local) {
            let shared = self.flag_of(local);
            let own = self.declare_flag(local, FlagState::Set, span, out);
            let parted = self.drop_flags.parted_mut();
            parted.own_flags.insert(local, own);
            if let Some(shared) = shared {
                parted.shared_flags.insert(local, shared);
            }
        }
    }

    /// What a departure of `local` sets, when it carries a flag.
    pub(in super::super) fn departure_mark_of(&self, local: LocalId) -> Option<DepartureMark> {
        self.drop_flags
            .parted()
            .departure_mark_of(local)
            .or_else(|| self.flag_of(local).map(DepartureMark::Flag))
    }

    /// The statement that sets `mark`.
    pub(in super::super) fn departure_mark_stmt(
        &mut self,
        mark: DepartureMark,
        span: Span,
    ) -> HirStmt {
        match mark {
            DepartureMark::Flag(flag) => self.departure_mark(flag, span),
            DepartureMark::ValueSelected { own, shared } => {
                self.value_selected_mark(own, shared, span)
            }
        }
    }

    /// The flag `local` declared for the values of its own, while it still
    /// reaches its set's value: the store into it then parts from that value.
    pub(in super::super) fn parting_flag(&self, local: LocalId) -> Option<LocalId> {
        let own = self.drop_flags.parted().own_flags.get(&local).copied()?;
        (self.flag_of(local) != Some(own)).then_some(own)
    }

    /// The store `store` into the parted member `target`, whose own flag is
    /// `own`: release behind `own` what an earlier store gave the name, move
    /// it to a fresh backing that `own` answers for, file its release in the
    /// block that declared it, and clear `own`.
    pub(in super::super) fn part_from_the_value(
        &mut self,
        target: LocalId,
        own: LocalId,
        store: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let HirExprKind::Assign(assign) = &store.kind else {
            return;
        };
        let name = Backed::Local(target);
        let declared_in = self
            .decl_scope
            .get(&target)
            .copied()
            .filter(|serial| self.scope_is_open(*serial));
        let Some(serial) = declared_in else {
            self.file_displaced_store(
                DisplacedStore::of(store),
                &displaced_leaked_site(LeakReason::DisplacedStoreUnplaced),
            );
            self.releases.rebind(name);
            return;
        };
        let release = match self.displaces_what_is_read_past(store) {
            true => {
                self.file_left_to_its_other_names(store);
                None
            }
            false => {
                let released = displaced_released_site();
                self.file_displaced_store(DisplacedStore::of(store), &released);
                let release = self.release_over_snapshot(target, span, out);
                Some(self.guarded_by_flag(own, release, span))
            }
        };
        let value = self.releases.rebind(name);
        self.drop_flags.enrol(value, own);
        if self.stored_value_is_owned(&assign.value) {
            self.file_release_in(target, Some(&assign.value), ReleasePlan::ByType, serial);
        }
        let state = match self.releases.holds_release(&name) {
            true => FlagState::Clear,
            false => FlagState::Set,
        };
        let mark = self.flag_assignment(own, state, span);
        self.store_epilogue.extend(release);
        self.store_epilogue.push(mark);
    }

    /// Hand the release `target` holds to a snapshot of its value, declared
    /// in `out` ahead of the store and filed on the same backing in the block
    /// `site` proved. `target` still reaches the backing on return, holding
    /// nothing; the caller moves it off.
    ///
    /// An exit that hands out a name read inside the value spares the snapshot, as it
    /// would have spared `target`.
    pub(in super::super) fn hand_release_to_snapshot(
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
        let held = self.build_expr(span, ty.clone(), HirExprKind::Local(target));
        let snapshot = self.snapshot_into_temp(held, span, out);
        self.pass_slots_to(snapshot, target, &ty);
        self.borrow_aliases.extend_readers(&target, &snapshot);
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
    use axle_hir::expr::HirLValue;
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirStmtKind;
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

    use super::*;
    use crate::tests;

    /// What a split leaves in a body: the flags in declaration order, those
    /// declared set, the flag each move sets, the flag each store clears, and
    /// each guarded release with the flag it reads and the local it frees.
    #[derive(Default)]
    struct Split {
        flags: Vec<LocalId>,
        declared_set: Vec<LocalId>,
        set: Vec<LocalId>,
        cleared: Vec<LocalId>,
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
                    let init = decl.init.as_ref().map(|init| &init.kind);
                    if matches!(init, Some(HirExprKind::BoolLiteral(true))) {
                        self.declared_set.push(decl.local);
                    }
                }
                HirStmtKind::Expression(expr) => {
                    if let HirExprKind::Assign(assign) = &expr.kind {
                        if let (HirLValue::Local(flag), HirExprKind::BoolLiteral(value)) =
                            (&assign.target, &assign.value.kind)
                        {
                            match value {
                                true => self.set.push(*flag),
                                false => self.cleared.push(*flag),
                            }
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
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) { sink(own b); }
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

    /// `let b = a; if (..) { a = new ..; }`: the shared value's release goes
    /// to a name that never leaves it, behind the flag the move of `b` sets,
    /// and `a` declares a flag of its own, set until the store clears it, that
    /// guards the release of what the store gave it.
    #[test]
    fn test_part_from_the_value_holds_the_shared_value_apart_and_flags_the_own_one() {
        let program = tests::analyze_code_uninlined(
            "fn sink(own xs : i64[]) : void {}
fn caller(n : i64) : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 1) { a = new i64[2]; a[0] = 2; }
    let read = a[0];
    if (n > 0) { sink(own b); }
    return read;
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
        let [shared_flag, own_flag] = split.flags[..] else {
            panic!("the shared value's flag and `a`'s own: {:?}", split.flags);
        };
        assert_eq!(
            split.declared_set,
            vec![own_flag],
            "`a` starts on the shared value"
        );
        assert_eq!(
            split.set,
            vec![shared_flag],
            "the move of `b` sets the shared flag"
        );
        assert_eq!(
            split.cleared,
            vec![own_flag],
            "the store gives `a` a value of its own"
        );
        let (a, b) = (local_named(f, "a"), local_named(f, "b"));
        let shared_releases: Vec<LocalId> = split
            .guarded
            .iter()
            .filter(|(flag, _)| *flag == shared_flag)
            .map(|(_, freed)| *freed)
            .collect();
        assert!(
            !shared_releases.is_empty()
                && shared_releases.iter().all(|freed| ![a, b].contains(freed)),
            "the shared value is released by a name that never leaves it: {:?}",
            split.guarded
        );
        assert!(
            split.guarded.contains(&(own_flag, a)),
            "the value `a` was given is released behind its own flag: {:?}",
            split.guarded
        );
    }
}

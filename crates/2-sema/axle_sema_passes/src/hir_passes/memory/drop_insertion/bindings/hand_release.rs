//! A binding whose value was released elsewhere, then handed a fresh one.
//!
//! Two things take the value a name holds away and leave the name behind: a
//! `drop a;` ([`Walker::free_stmt`]), and passing `a` to an `own` parameter,
//! whose callee releases it. Either takes the scope-exit release of the name
//! away for the whole body, which is right for the value that left and wrong for
//! the next one: `a = new Node(2);` after it gives the name an object nobody
//! releases. This module is the one place that gives the release back, and it
//! does so only when the store provably runs on every path that reaches the
//! exit the release will be emitted at. Where that cannot be shown the value
//! leaks, because a release on a path where `a` still names the departed value
//! is a double free.
//!
//! A move is noted only for a name that leaves **nowhere but** an argument of a
//! call on a statement's spine (`MovedLocals::rebindable`, from `moved_out`):
//! each such departure is one the walk sees, so a later one can take the
//! re-armed release off again. A departure the walk cannot see would release the
//! stored value twice.
//!
//! A name moved under a branch while the declaring block holds a fresh allocation
//! is not answered here: it carries a drop flag (`bindings::drop_flags`), which
//! states at run time which path moved it.
//!
//! Entry: a `drop local` walked as the first word on its backing, or a spine
//! call moving a rebindable local, records a [`HandRelease`]; a break or a
//! continue marks every record as jumped.
//! Exit: a store that passes the block rule below moves the name onto a fresh
//! backing and files the release in the block that declared it.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::fresh_storage::FreshStorage;
use crate::hir_passes::memory::drop_insertion::ledger::rearm::{RearmedName, StoreReach};
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan, Withheld};
use crate::hir_passes::memory::drop_insertion::ledger::scope::ScopeSerial;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// Every local a `drop` names anywhere in a body.
///
/// Read before the walk so a store parked in a block's tail can be lifted into
/// a statement, where the unwind snapshot of its value is taken before the
/// release is filed.
#[derive(Debug, Default)]
pub(in super::super) struct DroppedLocals {
    locals: HashSet<LocalId>,
}

impl DroppedLocals {
    /// The locals `body` drops by hand.
    pub(in super::super) fn in_body(body: &HirBlock) -> Self {
        let mut found = Self::default();
        found.visit_block(body);
        found
    }

    /// `true` when some `drop` in the body names `local`.
    pub(in super::super) fn contains(&self, local: LocalId) -> bool {
        self.locals.contains(&local)
    }
}

impl HirVisit for DroppedLocals {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let Some(operand) = stmt.kind.dropped_by_hand() {
            self.locals.extend(operand.peel_to_local());
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Whether control can leave a block between a `drop` and the store after it
/// without running that store.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum PathsAfterDrop {
    /// Every path from the `drop` to the end of its block runs what follows it.
    Straight,
    /// A `break` or `continue` was walked since the `drop`: a path may reach
    /// the code after the block with the freed object still in the name.
    Jumped,
}

/// A `drop local`, or a spine call moving `local`, the walk has passed and no
/// store has answered yet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) struct HandRelease {
    /// The block the `drop` or the call was written in.
    pub(in super::super) block: ScopeSerial,
    /// Whether a path out of that block has been seen since.
    pub(in super::super) paths: PathsAfterDrop,
}

impl HandRelease {
    /// Which stores may re-arm the release this answers: a statement of the
    /// declaring block, wherever the `drop` was, and a statement of the block
    /// the `drop` was written in while no jump out of it was walked since.
    pub(in super::super) fn reach(self) -> StoreReach {
        match self.paths {
            PathsAfterDrop::Straight => StoreReach::StraightFrom(self.block),
            PathsAfterDrop::Jumped => StoreReach::DeclaringBlock,
        }
    }
}

impl Walker<'_> {
    /// Record that the `drop` just walked is the first word on `local`'s
    /// backing, which the caller establishes: a backing already withheld —
    /// moved out, released in a deferred body, or dropped before — has a
    /// releaser this pass cannot see the end of, so a store after it must not
    /// file a second one.
    ///
    /// A record a jump already marked stays marked: the path that jumped past
    /// the earlier departure still reaches the code after its block with the
    /// departed value in the name, whatever a later departure does.
    pub(in super::super) fn note_hand_release(&mut self, local: LocalId) {
        let paths = match self.hand_released.get(&local) {
            Some(HandRelease {
                paths: PathsAfterDrop::Jumped,
                ..
            }) => PathsAfterDrop::Jumped,
            Some(HandRelease {
                paths: PathsAfterDrop::Straight,
                ..
            })
            | None => PathsAfterDrop::Straight,
        };
        let record = HandRelease {
            block: self.current_scope(),
            paths,
        };
        self.hand_released.insert(local, record);
    }

    /// Take `local`'s scope-exit release off the stack because something else
    /// releases the value it names now: the release of the backing — and of
    /// every name merged onto it — is spoken for, so the exits the cause does not
    /// dominate keep theirs and the ones it does run it once.
    ///
    /// Records the departure for a later store to answer, unless the backing was
    /// already withheld: its releaser is then one this pass cannot see the end of.
    pub(in super::super) fn withdraw_release(&mut self, local: LocalId, reason: Withheld) {
        let already_withheld = self.releases.is_withheld(&Backed::Local(local));
        let displaced = self.releases.withhold(Backed::Local(local), reason);
        self.honour(displaced);
        self.drop_scope_entry(local);
        if !already_withheld {
            self.note_hand_release(local);
        }
    }

    /// Note the moves `expr` makes unconditionally into a callee, for each name
    /// the pre-walk proved leaves nowhere else.
    ///
    /// A name still on the backing the pre-walk withheld is recorded as is. A
    /// name a store already re-armed holds a release of its own, which the
    /// callee now supersedes — it is withdrawn at once, before the call's unwind
    /// snapshot is taken, so a raise in the call never releases a value the
    /// callee took.
    pub(in super::super) fn note_own_moves(&mut self, expr: &HirExpr) {
        for local in self.tables.call_moves().spine_moves(expr) {
            // A flagged name is answered by its flag, whichever path moved it.
            if !self.rebindable_moves.contains(&local) || self.flag_of(local).is_some() {
                continue;
            }
            let name = Backed::Local(local);
            match self.releases.withheld_reason(&name).copied() {
                Some(Withheld::MovedOut) => self.note_hand_release(local),
                // Not withheld: a store re-armed the name, or a name merged onto
                // its backing holds the release. Either way the callee now
                // supersedes it, and leaving it filed would release the value twice.
                None => self.withdraw_release(local, Withheld::MovedOut),
                // Withheld for another reason: no release of this name's to hand
                // back or to take off.
                Some(
                    Withheld::ReleasedByHand
                    | Withheld::HandleIndexEscaped
                    | Withheld::TransitionConsumed
                    | Withheld::CallerOwned
                    | Withheld::LentOnSomePaths(_)
                    | Withheld::DisplacedFieldValue(_),
                ) => {}
            }
        }
    }

    /// A `break` or `continue` is being walked: every pending `drop` may now
    /// be followed, on some path, by code its store does not precede.
    pub(in super::super) fn mark_hand_releases_jumped(&mut self) {
        for record in self.hand_released.values_mut() {
            record.paths = PathsAfterDrop::Jumped;
        }
    }

    /// `true` when `store` assigns a local whose value this body may release
    /// elsewhere: one some `drop` names, or one a call takes by `own`.
    pub(in super::super) fn store_follows_a_release_elsewhere(&self, store: &HirExpr) -> bool {
        let HirExprKind::Assign(assign) = &store.kind else {
            return false;
        };
        let HirLValue::Local(target) = &assign.target else {
            return false;
        };
        let released_elsewhere = |local: LocalId| {
            self.dropped_by_hand.contains(local)
                || (self.rebindable_moves.contains(&local) && self.flag_of(local).is_none())
        };
        released_elsewhere(*target) || self.names_sharing(*target).any(released_elsewhere)
    }

    /// The other locals that reach the value `local` reaches now.
    fn names_sharing(&self, local: LocalId) -> impl Iterator<Item = LocalId> + '_ {
        self.releases
            .names_reaching(&Backed::Local(local))
            .iter()
            .filter_map(move |name| match name {
                Backed::Local(other) if *other != local => Some(*other),
                Backed::Local(_) | Backed::Param(_) | Backed::Field(..) => None,
            })
    }

    /// The pending departure a store into `local` answers, with the name it
    /// was recorded against.
    ///
    /// The departure is of the value, not of a name: after `let b = a;` a
    /// `drop b` releases what `a` reaches too, and a store into `a` gives `a`
    /// a value nobody else releases. A record kept against another name is
    /// read only when nothing was written against `local` itself: a name the
    /// pre-walk saw leave, or one released by hand somewhere, may depart in a
    /// way this walk does not see after the store, and its re-armed release
    /// would then run a second time.
    fn pending_departure(&self, local: LocalId) -> Option<(LocalId, HandRelease)> {
        if let Some(record) = self.hand_released.get(&local) {
            return Some((local, *record));
        }
        if self
            .releases
            .withheld_reason_against(&Backed::Local(local))
            .is_some()
        {
            return None;
        }
        self.names_sharing(local)
            .find_map(|other| Some((other, *self.hand_released.get(&other)?)))
    }

    /// Give `a = new T(..)` the release of the object it stores when the value
    /// `a` reaches was released elsewhere earlier, answering nothing: the
    /// ledger and the scope stack are the report.
    ///
    /// The name leaves the withheld backing for a fresh one, which is filed and
    /// registered in the block that declared the binding. The withheld backing
    /// keeps its verdict, so a second name on the freed object still releases
    /// nothing, and keeps the pending departure, so a store into that second
    /// name is answered the same way.
    pub(in super::super) fn rearm_after_hand_release(&mut self, store: &HirExpr) {
        let HirExprKind::Assign(assign) = &store.kind else {
            return;
        };
        let HirLValue::Local(local) = &assign.target else {
            return;
        };
        let Some((recorded_against, released)) = self.pending_departure(*local) else {
            return;
        };
        if !self.stores_an_owned_object(*local, &assign.value) {
            return;
        }
        let Some(site) = self.rearm_site(*local, released.reach()) else {
            return;
        };
        // Read before the re-arm moves `local` onto a fresh backing: the names
        // still on the released value inherit a record kept against `local`.
        let heir = self.names_sharing(*local).next();
        if recorded_against == *local {
            self.hand_released.remove(local);
            if let Some(heir) = heir {
                self.hand_released.entry(heir).or_insert(released);
            }
        }
        let name = RearmedName::StoredName {
            target: *local,
            value: &assign.value,
        };
        self.rearm(site, name, ReleasePlan::ByType);
    }

    /// `true` when `value` is storage this body owns and a scope-exit release
    /// of `local` can free: the binding is a single heap object or a dynamic
    /// array filed with the plan its type reads, not a view of a container's
    /// field, and the value is a heap allocation or a call that hands its result
    /// over.
    ///
    /// The allocation's escape verdict is not read. The departure itself marks
    /// every allocation the name reaches as escaping, the store's included, so
    /// the verdict always refuses here. What it would guard against is covered by
    /// the name: a value stored straight into `local` leaves the frame only
    /// through `local`; a name moved out in any way the walk cannot see is not
    /// recorded as departed (so nothing re-arms it), and one moved into a call
    /// the walk sees has its release taken off again by that call; a returned
    /// name is kept by the exit that returns it.
    fn stores_an_owned_object(&self, local: LocalId, value: &HirExpr) -> bool {
        let Some(ty) = self.local_tys.get(&local) else {
            return false;
        };
        // The declaration's own allocation escapes through the same departure,
        // so the binding usually never had a filing: no plan reads as the type's.
        let filed_by_type = matches!(
            self.releases.plan(&Backed::Local(local)),
            None | Some(ReleasePlan::ByType)
        );
        let owns_storage = ty.is_dynamic_array() || self.owned_object_drop(ty).is_some();
        filed_by_type
            && owns_storage
            && self.stored_value_is_owned(value)
            && self.container_slot_of(local).is_none()
    }

    /// `true` when `value` is storage this body owns the moment it is stored,
    /// and a scope-exit release of the name can free ([`FreshStorage`]).
    ///
    /// A frame-resident array is excluded: the frame reclaims it, and a release
    /// would hand a stack address to the allocator.
    pub(in super::super) fn stored_value_is_owned(&self, value: &HirExpr) -> bool {
        FreshStorage::of(value, self.callee_returns()).is_released_by_the_binding()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::LocalId;

    use axle_hir::stmt::{HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

    use super::{HandRelease, PathsAfterDrop};
    use crate::hir_passes::memory::drop_insertion::ledger::rearm::RearmSite;
    use crate::hir_passes::memory::drop_insertion::test_support::with_walker;
    use crate::tests;
    use crate::tests::user_fn;

    /// The local every case below stores into.
    const TARGET: u32 = 0;

    /// How many array releases free `local`.
    struct ReleasesOf {
        local: LocalId,
        count: usize,
    }

    impl HirVisit for ReleasesOf {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::FreeArray { ptr, .. } | HirStmtKind::DropArray { ptr, .. } =
                &stmt.kind
            {
                if ptr.peel_to_local() == Some(self.local) {
                    self.count += 1;
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }

    /// `drop b` after `let b = a;` releases the value `a` reaches too, so the
    /// store into `a` that follows gives `a` a value nobody else releases: it
    /// is re-armed through the value, whichever name the `drop` was written
    /// against.
    #[test]
    fn test_rearm_after_hand_release_follows_the_value_a_drop_released() {
        let program = tests::analyze_code_uninlined(
            "fn caller() : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    drop b;
    a = new i64[2];
    a[0] = 2;
    return a[0];
}
",
        );
        let f = user_fn(&program, "caller");
        let a = f
            .locals
            .iter()
            .find(|local| local.name == "a")
            .map(|local| local.id)
            .expect("the fixture declares `a`");
        let mut releases = ReleasesOf { local: a, count: 0 };
        releases.visit_block(&f.body);
        assert_eq!(releases.count, 1, "the stored value is released once");
    }

    /// A binding declared in an outer block, with a `drop` written in an inner
    /// one: the shape `for (..) { drop a; a = new T(..); }` walks.
    #[test]
    fn test_rearm_site_is_the_declaring_block_for_a_straight_store_after_the_drop() {
        with_walker(|w| {
            let outer = w.exits.open().expect("a serial is available");
            w.decl_scope.insert(LocalId::new(TARGET), outer);
            let inner = w.exits.open().expect("a serial is available");
            let released = HandRelease {
                block: inner,
                paths: PathsAfterDrop::Straight,
            };
            assert_eq!(
                w.rearm_site(LocalId::new(TARGET), released.reach())
                    .map(RearmSite::scope),
                Some(outer)
            );
        });
    }

    /// A jump out of the dropping block since the `drop` may reach the code
    /// after it with the freed object still in the name.
    #[test]
    fn test_rearm_site_is_refused_after_a_jump_out_of_the_dropping_block() {
        with_walker(|w| {
            let outer = w.exits.open().expect("a serial is available");
            w.decl_scope.insert(LocalId::new(TARGET), outer);
            let inner = w.exits.open().expect("a serial is available");
            let released = HandRelease {
                block: inner,
                paths: PathsAfterDrop::Straight,
            };
            w.hand_released.insert(LocalId::new(TARGET), released);
            w.mark_hand_releases_jumped();
            let jumped = w.hand_released[&LocalId::new(TARGET)];
            assert_eq!(
                w.rearm_site(LocalId::new(TARGET), jumped.reach())
                    .map(RearmSite::scope),
                None
            );
        });
    }

    /// A second departure after a jump keeps the jump: the path that left the
    /// block after the first departure still reaches the code after it with
    /// that value in the name, so a store in the second departure's block
    /// re-arms nothing.
    #[test]
    fn test_note_hand_release_a_second_departure_keeps_an_earlier_jump() {
        with_walker(|w| {
            let outer = w.exits.open().expect("a serial is available");
            w.decl_scope.insert(LocalId::new(TARGET), outer);
            let _first = w.exits.open().expect("a serial is available");
            w.note_hand_release(LocalId::new(TARGET));
            w.mark_hand_releases_jumped();
            let _closed = w.exits.close().expect("the first block is open");
            let _second = w.exits.open().expect("a serial is available");
            w.note_hand_release(LocalId::new(TARGET));
            let record = w.hand_released[&LocalId::new(TARGET)];
            assert_eq!(record.paths, PathsAfterDrop::Jumped);
            assert_eq!(
                w.rearm_site(LocalId::new(TARGET), record.reach())
                    .map(RearmSite::scope),
                None
            );
        });
    }

    /// A store in a block that is neither the declaring one nor the dropping
    /// one runs on some paths only.
    #[test]
    fn test_rearm_site_is_refused_for_a_store_in_an_unrelated_block() {
        with_walker(|w| {
            let outer = w.exits.open().expect("a serial is available");
            w.decl_scope.insert(LocalId::new(TARGET), outer);
            let dropping = w.exits.open().expect("a serial is available");
            let released = HandRelease {
                block: dropping,
                paths: PathsAfterDrop::Straight,
            };
            w.exits.close().expect("the dropping block closes");
            let _sibling = w.exits.open().expect("a serial is available");
            assert_eq!(
                w.rearm_site(LocalId::new(TARGET), released.reach())
                    .map(RearmSite::scope),
                None
            );
        });
    }

    /// A store directly in the declaring block is reached on every path to the
    /// exit, whatever happened to the binding before it.
    #[test]
    fn test_rearm_site_accepts_the_declaring_block_after_a_jump() {
        with_walker(|w| {
            let declaring = w.exits.open().expect("a serial is available");
            w.decl_scope.insert(LocalId::new(TARGET), declaring);
            let released = HandRelease {
                block: declaring,
                paths: PathsAfterDrop::Jumped,
            };
            assert_eq!(
                w.rearm_site(LocalId::new(TARGET), released.reach())
                    .map(RearmSite::scope),
                Some(declaring)
            );
        });
    }
}

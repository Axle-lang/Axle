//! A binding released by hand, then handed a fresh object.
//!
//! `drop a;` takes the scope-exit release of `a` away for good
//! ([`Walker::free_stmt`]), which is right for the value it freed and wrong for
//! the next one: `a = new Node(2);` after it gives the name an object nobody
//! releases. This module is the one place that gives the release back, and it
//! does so only when the store provably runs on every path that reaches the
//! exit the release will be emitted at. Where that cannot be shown the object
//! leaks, because a release on a path where `a` still names the freed object is
//! a double free.
//!
//! Entry: a `drop local` walked as the first word on its backing records a
//! [`HandRelease`]; a break or a continue marks every record as jumped.
//! Exit: a store that passes the block rule below moves the name onto a fresh
//! backing and files the release in the block that declared it.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId};

use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan};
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
        if let HirStmtKind::Free(operand) = &stmt.kind {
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

/// A `drop local` the walk has passed and no store has answered yet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) struct HandRelease {
    /// The block the `drop` was written in.
    pub(in super::super) block: ScopeSerial,
    /// Whether a path out of that block has been seen since.
    pub(in super::super) paths: PathsAfterDrop,
}

impl Walker<'_> {
    /// Record that the `drop` just walked is the first word on `local`'s
    /// backing, which the caller establishes: a backing already withheld —
    /// moved out, released in a deferred body, or dropped before — has a
    /// releaser this pass cannot see the end of, so a store after it must not
    /// file a second one.
    pub(in super::super) fn note_hand_release(&mut self, local: LocalId) {
        let record = HandRelease {
            block: self.current_scope(),
            paths: PathsAfterDrop::Straight,
        };
        self.hand_released.insert(local, record);
    }

    /// A `break` or `continue` is being walked: every pending `drop` may now
    /// be followed, on some path, by code its store does not precede.
    pub(in super::super) fn mark_hand_releases_jumped(&mut self) {
        for record in self.hand_released.values_mut() {
            record.paths = PathsAfterDrop::Jumped;
        }
    }

    /// `true` when `store` assigns a local some `drop` of this body names.
    pub(in super::super) fn store_follows_a_hand_drop(&self, store: &HirExpr) -> bool {
        let HirExprKind::Assign(assign) = &store.kind else {
            return false;
        };
        matches!(&assign.target, HirLValue::Local(local) if self.dropped_by_hand.contains(*local))
    }

    /// Give `a = new T(..)` the release of the object it stores when `a` was
    /// released by hand earlier, answering nothing: the ledger and the scope
    /// stack are the report.
    ///
    /// The name leaves the withheld backing for a fresh one, which is filed and
    /// registered in the block that declared the binding. The withheld backing
    /// keeps its verdict, so a second name on the freed object still releases
    /// nothing.
    pub(in super::super) fn rearm_after_hand_release(&mut self, store: &HirExpr) {
        let HirExprKind::Assign(assign) = &store.kind else {
            return;
        };
        let HirLValue::Local(local) = &assign.target else {
            return;
        };
        let Some(released) = self.hand_released.get(local).copied() else {
            return;
        };
        if !self.stores_an_owned_object(*local, &assign.value) {
            return;
        }
        let Some(scope) = self.rearm_scope(*local, released) else {
            return;
        };
        self.hand_released.remove(local);
        let _ = self.releases.rebind(Backed::Local(*local));
        self.file_release_in(*local, Some(&assign.value), ReleasePlan::ByType, scope);
    }

    /// The block the new release is owed at, or `None` when some path to it
    /// could still hold the freed object.
    ///
    /// Two stores qualify:
    ///
    /// * a store directly in the declaring block, wherever the `drop` was —
    ///   control reaches every later statement of that block, and the exit the
    ///   release is emitted at, only by running it;
    /// * a store in the block the `drop` was written in, when no jump out of
    ///   that block was seen since and no handler is open. A handler can resume
    ///   after the block with the `drop` run and the store not.
    fn rearm_scope(&self, local: LocalId, released: HandRelease) -> Option<ScopeSerial> {
        let declared_in = self.decl_scope.get(&local).copied()?;
        if !self.scope_is_open(declared_in) {
            return None;
        }
        let here = self.current_scope();
        let in_declaring_block = declared_in == here;
        let straight_from_the_drop = released.block == here
            && released.paths == PathsAfterDrop::Straight
            && !self.exits.is_under_handler();
        (in_declaring_block || straight_from_the_drop).then_some(declared_in)
    }

    /// `true` when `value` is an object this body owns and a scope-exit release
    /// of `local` can free: the binding is a single heap object filed with the
    /// plan its type reads, not a view of a container's field, and the value is
    /// a heap allocation or a call that hands its result over.
    ///
    /// The allocation's escape verdict is not read. The `drop` itself marks every
    /// allocation the name reaches as escaping, the store's included, so the
    /// verdict always refuses here. What it would guard against is covered by
    /// the name: a value stored straight into `local` leaves the frame only
    /// through `local`, a name moved out anywhere in the body is withheld before
    /// the walk (so its `drop` records nothing to re-arm), and a returned name is
    /// kept by the exit that returns it.
    fn stores_an_owned_object(&self, local: LocalId, value: &HirExpr) -> bool {
        let Some(ty) = self.local_tys.get(&local) else {
            return false;
        };
        // The declaration's own allocation escapes through the same `drop`, so
        // the binding usually never had a filing: no plan reads as the type's.
        let filed_by_type = matches!(
            self.releases.plan(&Backed::Local(local)),
            None | Some(ReleasePlan::ByType)
        );
        let owns_object = self.owned_object_drop(ty).is_some();
        let owned_value = matches!(value.kind, HirExprKind::HeapAlloc(_))
            || self.call_returns_fresh_owned(Some(value));
        filed_by_type && owns_object && owned_value && self.container_slot_of(local).is_none()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::LocalId;

    use super::{HandRelease, PathsAfterDrop};
    use crate::hir_passes::memory::drop_insertion::test_support::with_walker;

    /// The local every case below stores into.
    const TARGET: u32 = 0;

    /// A binding declared in an outer block, with a `drop` written in an inner
    /// one: the shape `for (..) { drop a; a = new T(..); }` walks.
    #[test]
    fn test_rearm_scope_is_the_declaring_block_for_a_straight_store_after_the_drop() {
        with_walker(|w| {
            let outer = w.exits.open().expect("a serial is available");
            w.decl_scope.insert(LocalId::new(TARGET), outer);
            let inner = w.exits.open().expect("a serial is available");
            let released = HandRelease {
                block: inner,
                paths: PathsAfterDrop::Straight,
            };
            assert_eq!(w.rearm_scope(LocalId::new(TARGET), released), Some(outer));
        });
    }

    /// A jump out of the dropping block since the `drop` may reach the code
    /// after it with the freed object still in the name.
    #[test]
    fn test_rearm_scope_is_refused_after_a_jump_out_of_the_dropping_block() {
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
            assert_eq!(w.rearm_scope(LocalId::new(TARGET), jumped), None);
        });
    }

    /// A store in a block that is neither the declaring one nor the dropping
    /// one runs on some paths only.
    #[test]
    fn test_rearm_scope_is_refused_for_a_store_in_an_unrelated_block() {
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
            assert_eq!(w.rearm_scope(LocalId::new(TARGET), released), None);
        });
    }

    /// A store directly in the declaring block is reached on every path to the
    /// exit, whatever happened to the binding before it.
    #[test]
    fn test_rearm_scope_accepts_the_declaring_block_after_a_jump() {
        with_walker(|w| {
            let declaring = w.exits.open().expect("a serial is available");
            w.decl_scope.insert(LocalId::new(TARGET), declaring);
            let released = HandRelease {
                block: declaring,
                paths: PathsAfterDrop::Jumped,
            };
            assert_eq!(
                w.rearm_scope(LocalId::new(TARGET), released),
                Some(declaring)
            );
        });
    }
}

//! Which release of an exit batch can be the one that frees its object.
//!
//! Two bindings that alias one `Shared<T>` allocation each hold a share, so the
//! count is at least two at the first of their releases and only the last of
//! them can reach zero. The batch is emitted in a fixed order and a popped frame
//! is emitted whole — nothing can withdraw an entry once the frame is gone — so
//! "released later in this batch" is exactly "its share is still counted here".
//!
//! Entry: the entries one exit is about to emit, in emission order. Exit: every
//! release a co-owner's release follows is stamped `LastDrop::RuledOut` on the
//! HIR, and every other site keeps `LastDrop::Possible`.
//!
//! The answer is per batch rather than per function, which is what keeps it
//! sound: a release the *enclosing* frames still hold is not counted, so a site
//! left `Possible` may still be a last drop and never misses one.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{CleanupSetId, LocalId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExprKind;
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor;

use super::scope::{CleanupEntry, ExitEdge};
use crate::hir_passes::memory::drop_insertion::walk::terminates;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// The one door an exit batch passes through before it is emitted: read the
    /// batch's release order into `ruled_out`, then hand the batch back.
    ///
    /// Every emitter of a batch goes through here, [`Self::mark_release_order`]
    /// has no other caller, and `mk_dec_stmt` reads what that left — so the
    /// answer describes the batch being emitted and never an earlier one. A
    /// caller that looped over its entries directly would read whichever batch
    /// was emitted last, and a release wrongly held `RuledOut` emits no free at
    /// all: the object leaks, and nothing goes red.
    ///
    /// The batch holds the entries that run on `edge` and no others: an entry
    /// owed at raising exits only never reaches a normal exit, and one owed at
    /// normal exits only never reaches a raise, whatever list the caller
    /// collected.
    ///
    /// The batch is cut after the first `defer` that leaves the frame, which is
    /// where the emitter stops ([`Self::push_entry`]). A co-owner whose release
    /// sits past that cut is never emitted, so counting it would rule out a
    /// release that is then the last one run.
    pub(in super::super) fn batch(
        &mut self,
        mut entries: Vec<CleanupEntry>,
        edge: ExitEdge,
    ) -> Vec<CleanupEntry> {
        entries.retain(|entry| entry.exit_paths().runs_on(edge));
        let reached = entries
            .iter()
            .position(|e| matches!(e, CleanupEntry::Defer(body) if terminates::stmt_exits(body)))
            .map_or(entries.len(), |at| at + 1);
        entries.truncate(reached);
        self.mark_release_order(&entries);
        entries
    }

    /// The identity of the cleanup list `entries` produces, for the sites that
    /// replay it.
    ///
    /// A batch that is nothing but releases takes an id its twins share;
    /// a batch holding a `defer` body does not — that body is user code, and a
    /// second site would run it against its own frame — so it answers
    /// [`CleanupSetId::UNSHAREABLE`] and codegen gives it an arm of its own.
    pub(in super::super) fn cleanup_set_of(&mut self, entries: &[CleanupEntry]) -> CleanupSetId {
        let mut key: Vec<LocalId> = Vec::with_capacity(entries.len());
        for entry in entries {
            match entry {
                CleanupEntry::Release(local)
                | CleanupEntry::ReleaseAfterTasks(local)
                | CleanupEntry::ReleaseOnRaise(local) => key.push(*local),
                CleanupEntry::Defer(_) | CleanupEntry::ReleaseWrittenField(_) => {
                    return CleanupSetId::UNSHAREABLE
                }
            }
        }
        if key.is_empty() {
            return CleanupSetId::UNSHAREABLE;
        }
        if let Some(id) = self.unwind_sets.get(&key) {
            return *id;
        }
        // `len() + 1`, so the first set interned is `1` and `NonZeroU32` holds
        // one for every set.
        let id = CleanupSetId::shared(self.unwind_sets.len() as u32 + 1);
        self.unwind_sets.insert(key, id);
        id
    }

    /// Record, for the batch about to be emitted, which of its releases cannot
    /// be the one that frees the object.
    ///
    /// Two bindings that alias one `Shared<T>` allocation each hold a share, so
    /// the count is at least two at the first of their releases and only the
    /// last of them can reach zero. The batch is emitted in the order
    /// [`Self::batch`] returns and a popped frame is emitted whole —
    /// nothing can withdraw an entry once the frame is gone — so "released
    /// later in this batch" is exactly "its share is still counted here".
    ///
    /// The answer is per batch rather than per function, which is what keeps it
    /// sound: a release the *enclosing* frames still hold is not counted, so a
    /// site this leaves `Possible` may still be a last drop and never misses
    /// one.
    pub(super) fn mark_release_order(&mut self, entries: &[CleanupEntry]) {
        let mut last_of_root: HashMap<LocalId, usize> = HashMap::new();
        for (i, entry) in entries.iter().enumerate() {
            if let Some(local) = entry.released_local() {
                last_of_root.insert(self.release_root(local), i);
            }
        }
        self.ruled_out.clear();
        for (i, entry) in entries.iter().enumerate() {
            if let Some(local) = entry.released_local() {
                if last_of_root.get(&self.release_root(local)) != Some(&i) {
                    self.ruled_out.insert(local);
                }
            }
        }
    }

    /// The allocation `local`'s share came from, following a chain of bare-local
    /// initialisers. A local no alias edge names is its own root.
    fn release_root(&self, local: LocalId) -> LocalId {
        let mut root = local;
        // Bounded: the map is acyclic by construction (an initialiser reads a
        // binding declared before it), and the bound makes that a fact of the
        // walk rather than of the input.
        for _ in 0..self.shared_roots.len() {
            match self.shared_roots.get(&root) {
                Some(next) => root = *next,
                None => break,
            }
        }
        root
    }
}

/// The local each `Shared<T>` alias's share came from — `let alias = cur`, and
/// only that shape.
///
/// A **bare local** initialiser, because a projection (`let a = obj.field`)
/// aliases a reference a container owns, whose release is a different statement
/// with a different answer. Two exclusions, each turning a would-be wrong answer
/// into the conservative one:
///
/// * a binding `refcount_balance` proved **net-zero** took no share at all, so
///   its release is not one the count waits for;
/// * a **re-pointed** binding (`cur = other`) releases whatever it holds at
///   scope exit, which is no longer what its initialiser named — so it is not a
///   co-owner of the object its alias holds.
pub(in super::super) fn shared_alias_roots(
    f: &HirFunction,
    local_tys: &HashMap<LocalId, HirType>,
    net_zero: &HashSet<LocalId>,
    rebound: &HashSet<LocalId>,
) -> HashMap<LocalId, LocalId> {
    let mut roots = AliasRoots {
        local_tys,
        net_zero,
        rebound,
        out: HashMap::new(),
    };
    visitor::walk_hir_block(&mut roots, &f.body);
    roots.out
}

struct AliasRoots<'a> {
    local_tys: &'a HashMap<LocalId, HirType>,
    net_zero: &'a HashSet<LocalId>,
    rebound: &'a HashSet<LocalId>,
    out: HashMap<LocalId, LocalId>,
}

impl visitor::HirVisit for AliasRoots<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                if let HirExprKind::Local(root) = &init.kind {
                    if self.holds_a_share(decl.local) && self.holds_a_share(*root) {
                        self.out.insert(decl.local, *root);
                    }
                }
            }
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

impl AliasRoots<'_> {
    /// Whether a release of `local` is one the object's count has to wait for.
    fn holds_a_share(&self, local: LocalId) -> bool {
        !self.net_zero.contains(&local)
            && !self.rebound.contains(&local)
            && self
                .local_tys
                .get(&local)
                .is_some_and(|ty| matches!(ty.peel_nullable(), HirType::HeapShared(_)))
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;

    use axle_hir::expr::HirExpr;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::Fixture;

    fn release(id: u32) -> CleanupEntry {
        CleanupEntry::Release(LocalId::new(id))
    }

    fn returning_defer() -> CleanupEntry {
        CleanupEntry::Defer(Box::new(HirStmt::new(
            HirStmtKind::Return(None),
            Span::new(0, 1),
        )))
    }

    /// `a` aliases `b`, so `a`'s release is ruled out whenever `b`'s follows it.
    fn aliasing_walker(fx: &mut Fixture) -> Walker<'_> {
        let mut w = Fixture::walker(fx);
        w.shared_roots.insert(LocalId::new(0), LocalId::new(1));
        w
    }

    /// Control: with nothing leaving the frame, the co-owner that follows rules
    /// the earlier release out.
    #[test]
    fn test_batch_rules_out_a_release_a_co_owner_follows() {
        let mut fx = Fixture::new();
        let mut w = aliasing_walker(&mut fx);
        w.batch(vec![release(0), release(1)], ExitEdge::Normal);
        assert!(w.ruled_out.contains(&LocalId::new(0)));
    }

    /// The co-owner sits past a `defer` that returns, so it is never emitted:
    /// the release before the `defer` is the last one run and keeps its test.
    #[test]
    fn test_batch_does_not_count_a_co_owner_past_a_leaving_defer() {
        let mut fx = Fixture::new();
        let mut w = aliasing_walker(&mut fx);
        let emitted = w.batch(
            vec![release(0), returning_defer(), release(1)],
            ExitEdge::Normal,
        );
        assert_eq!(emitted.len(), 2, "the batch ends at the leaving defer");
        assert!(w.ruled_out.is_empty());
    }

    /// A defer whose body falls through, so the batch runs past it.
    fn falls_through_defer() -> CleanupEntry {
        CleanupEntry::Defer(Box::new(HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            )),
            Span::new(0, 1),
        )))
    }

    /// A defer whose body is a `break`, which leaves the frame it sits in.
    fn leaving_defer() -> CleanupEntry {
        CleanupEntry::Defer(Box::new(HirStmt::new(HirStmtKind::Break, Span::new(0, 1))))
    }

    /// Each alias link hands its share to the next, so every release but the one
    /// at the end of the chain is counted through a co-owner. A one-step root
    /// would hold the middle link as the last of its root and rule nothing out.
    #[test]
    fn test_batch_rules_out_every_release_in_an_alias_chain_but_the_last() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        w.shared_roots.insert(LocalId::new(0), LocalId::new(1));
        w.shared_roots.insert(LocalId::new(1), LocalId::new(2));
        w.batch(vec![release(0), release(1), release(2)], ExitEdge::Normal);
        assert!(w.ruled_out.contains(&LocalId::new(0)));
        assert!(w.ruled_out.contains(&LocalId::new(1)));
        assert!(
            !w.ruled_out.contains(&LocalId::new(2)),
            "the last share in the chain is the one that can reach zero"
        );
    }

    /// Without any alias edge no two releases share an allocation, so none can be
    /// the one a co-owner still counts.
    #[test]
    fn test_batch_rules_out_nothing_when_no_releases_share_an_allocation() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        w.batch(vec![release(0), release(1)], ExitEdge::Normal);
        assert!(w.ruled_out.is_empty());
    }

    /// When the root is released after its alias, the alias is the earlier
    /// release and the one ruled out.
    #[test]
    fn test_batch_rules_out_the_alias_when_the_root_is_released_after_it() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        w.shared_roots.insert(LocalId::new(1), LocalId::new(0));
        w.batch(vec![release(1), release(0)], ExitEdge::Normal);
        assert!(w.ruled_out.contains(&LocalId::new(1)));
        assert!(
            !w.ruled_out.contains(&LocalId::new(0)),
            "the root's release is the last of its allocation and keeps its test"
        );
    }

    /// A defer that falls through does not end the batch, so a co-owner after it
    /// is still counted against the release before it.
    #[test]
    fn test_batch_does_not_cut_at_a_defer_that_falls_through() {
        let mut fx = Fixture::new();
        let mut w = aliasing_walker(&mut fx);
        let emitted = w.batch(
            vec![release(0), falls_through_defer(), release(1)],
            ExitEdge::Normal,
        );
        assert_eq!(emitted.len(), 3, "only a defer that leaves cuts the batch");
        assert!(w.ruled_out.contains(&LocalId::new(0)));
    }

    /// A batch replaces the verdict of the one before it: a release that is the
    /// last of its allocation in the new batch is no longer ruled out.
    #[test]
    fn test_batch_clears_the_verdict_of_an_earlier_batch() {
        let mut fx = Fixture::new();
        let mut w = aliasing_walker(&mut fx);
        w.batch(vec![release(0), release(1)], ExitEdge::Normal);
        assert!(w.ruled_out.contains(&LocalId::new(0)));
        w.batch(vec![release(0)], ExitEdge::Normal);
        assert!(
            w.ruled_out.is_empty(),
            "a stale verdict would strip the release of its test"
        );
    }

    /// An alias released alone has no co-owner later in its batch, so its release
    /// keeps its test.
    #[test]
    fn test_batch_leaves_an_alias_released_alone_unruled() {
        let mut fx = Fixture::new();
        let mut w = aliasing_walker(&mut fx);
        w.batch(vec![release(0)], ExitEdge::Normal);
        assert!(w.ruled_out.is_empty());
    }

    /// The same release order names the same cleanup list, so two sites that
    /// replay it share one identity.
    #[test]
    fn test_cleanup_set_of_gives_one_release_order_one_id() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        let first = w.cleanup_set_of(&[release(0), release(1)]);
        let second = w.cleanup_set_of(&[release(0), release(1)]);
        assert_eq!(first, second);
    }

    /// Codegen replays a set in the order it names, so the same locals in another
    /// order are a different list and a different identity.
    #[test]
    fn test_cleanup_set_of_distinguishes_a_reordered_release_list() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        let forward = w.cleanup_set_of(&[release(0), release(1)]);
        let reverse = w.cleanup_set_of(&[release(1), release(0)]);
        assert_ne!(forward, reverse);
    }

    /// A list holding a defer body is user code, which a second site must not
    /// replay against its own frame.
    #[test]
    fn test_cleanup_set_of_a_list_holding_a_defer_is_unshareable() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        assert_eq!(
            w.cleanup_set_of(&[release(0), falls_through_defer()]),
            CleanupSetId::UNSHAREABLE
        );
    }

    /// An empty list releases nothing, so it has no set for a site to replay.
    #[test]
    fn test_cleanup_set_of_an_empty_list_is_unshareable() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        assert_eq!(w.cleanup_set_of(&[]), CleanupSetId::UNSHAREABLE);
    }

    /// Sets are numbered from one in the order they are first interned, which is
    /// what keeps every id non-zero.
    #[test]
    fn test_cleanup_set_of_numbers_each_new_list_from_one() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        let first = w.cleanup_set_of(&[release(0)]);
        let second = w.cleanup_set_of(&[release(1)]);
        assert_eq!(first, CleanupSetId::shared(1));
        assert_eq!(second, CleanupSetId::shared(2));
    }

    /// A defer that leaves at the head of the batch cuts it before anything else
    /// runs, so the release after it is never emitted.
    #[test]
    fn test_batch_cuts_at_a_leaving_defer_at_the_head() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        let emitted = w.batch(vec![leaving_defer(), release(0)], ExitEdge::Normal);
        assert_eq!(emitted.len(), 1, "the batch ends at the leaving defer");
        assert!(w.ruled_out.is_empty());
    }

    fn field_release() -> CleanupEntry {
        CleanupEntry::ReleaseWrittenField(vec![HirStmt::new(
            HirStmtKind::Return(None),
            Span::new(0, 1),
        )])
    }

    /// A release owed at raising exits only never reaches a normal exit, and a
    /// release owed at normal exits only never reaches a raise, whatever list
    /// the caller collected: the batch is the one filter both edges read.
    #[test]
    fn test_batch_keeps_each_entry_to_the_edges_it_is_owed_at() {
        let mut fx = Fixture::new();
        let mut w = Fixture::walker(&mut fx);
        let after_tasks = CleanupEntry::ReleaseAfterTasks(LocalId::new(2));
        let entries = || vec![release(0), field_release(), after_tasks.clone()];
        let normal = w.batch(entries(), ExitEdge::Normal);
        let raising = w.batch(entries(), ExitEdge::Raising);
        let kinds = |batch: &[CleanupEntry]| -> Vec<bool> {
            batch
                .iter()
                .map(|entry| matches!(entry, CleanupEntry::ReleaseWrittenField(_)))
                .collect()
        };
        assert_eq!(kinds(&normal), vec![false, false]);
        assert_eq!(kinds(&raising), vec![false, true]);
    }
}

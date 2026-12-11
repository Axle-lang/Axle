//! The one escape-propagation fixpoint, shared by both promotion stages.
//!
//! A `let`-init origin map ([`super::OriginMap`]) records where a binding's
//! value came from at its declaration and nowhere else, so a later
//! `q = p` / `q = new T()` launders a value into a slot the map cannot see.
//! Both stages therefore record those reassignments during their walk and
//! reconcile them afterwards: **if a target slot escapes, everything
//! reassigned into it escapes, transitively through alias chains**.
//!
//! That reconciliation is one rule, and it lives here once. The stack stage
//! ([`super::collector`]) and the arena stage (`super::arena::frame_escape`)
//! each feed it their own seeds and edges and read the closed allocation set
//! back.
//!
//! Entry invariant: the caller's walk is finished, so the edge list is
//! complete. Exit invariant: the returned set is closed under the edges — a
//! least fixpoint, not a truncated one; [`propagate_bounded`] enqueues each
//! node once and stops when the queue empties, so there is no budget to
//! exhaust and no partial result to guard against.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_sema_kernel::dataflow::propagate_bounded;

use super::OriginMap;

/// What a reassignment `target = rhs` may store into `target`. Recorded
/// during a walk and reconciled by [`seal`] once the escaping slots are known.
pub(super) enum ReassignSource {
    /// The RHS resolves to this allocation node.
    Origin(HirNodeId),
    /// The RHS is an alias of another local (`q = p`) — escape flows
    /// transitively from `target` to this source slot.
    Alias(LocalId),
}

/// The seeds and edges of one seal.
///
/// The two sets and the edge list travel together through both stages and
/// two of them are `HashSet`s of near-identical shape, so they are a named
/// group rather than four positionals (CONV-014).
pub(super) struct SealPlan<'a> {
    /// Local slots observed in an escaping read position — the seeds.
    pub(super) escaped_locals: HashSet<LocalId>,
    /// Allocations already known to escape. They propagate nothing further
    /// (an allocation holds no slot), so they are carried straight into the
    /// result rather than walked.
    pub(super) escaped_allocs: HashSet<HirNodeId>,
    /// Every `(target_slot, source)` reassignment the walk recorded.
    pub(super) reassigns: &'a [(LocalId, ReassignSource)],
    /// The `let`-init origins, consulted to escape an alias source's own
    /// allocation alongside the source slot.
    pub(super) origins: &'a OriginMap<'a>,
}

/// Close `plan.escaped_allocs` under the reassignment edges: the allocations
/// that escape once every laundering path is followed.
///
/// # The rule, stated once
///
/// From an escaping slot the escape reaches (a) every allocation reassigned
/// into it and (b) every alias source slot, **and that source's own
/// `let`-init origin, unconditionally** — not only when the source slot was
/// newly marked. Conditioning the origin on a fresh insertion loses it
/// whenever the slot was already escaping for another reason, and the
/// allocation it holds is then promoted while a live pointer to it survives
/// the frame.
///
/// Which way that runs: escaping an origin the program could have kept
/// promotable costs an allocation tier (a heap block where an arena or stack
/// block would have done); failing to escape one that does leak out is a
/// use-after-free.
pub(super) fn seal(plan: SealPlan<'_>) -> HashSet<HirNodeId> {
    let SealPlan {
        escaped_locals,
        escaped_allocs,
        reassigns,
        origins,
    } = plan;

    let mut idx = EdgeIndex::default();
    for (target, src) in reassigns {
        let from = Node::Slot(*target);
        match src {
            ReassignSource::Origin(node) => idx.edge(from, Node::Alloc(*node)),
            ReassignSource::Alias(source) => {
                idx.edge(from, Node::Slot(*source));
                for origin in origins.origins_of_local(*source) {
                    idx.edge(from, Node::Alloc(*origin));
                }
            }
        }
    }

    // A seed slot the edges never mention reaches nothing and is not in the
    // universe. Every id the successor relation can yield was interned above, so
    // the universe covers the relation exactly — the caller-owned-universe
    // contract `propagate_bounded` states.
    let seeds: Vec<u32> = escaped_locals
        .iter()
        .filter_map(|slot| idx.index.get(&Node::Slot(*slot)).copied())
        .collect();
    let reached = propagate_bounded(idx.nodes.len(), seeds, |n| {
        idx.succ.get(n as usize).cloned().unwrap_or_default()
    });

    let mut out = escaped_allocs;
    for (dense, hit) in reached.iter().enumerate() {
        if let (true, Some(Node::Alloc(node))) = (*hit, idx.nodes.get(dense)) {
            out.insert(*node);
        }
    }
    out
}

/// A node of the propagation: the two id families the seal mixes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Node {
    /// A local slot.
    Slot(LocalId),
    /// An allocation site, by its `HirNodeId`.
    Alloc(HirNodeId),
}

/// The reassignment edges, densified.
///
/// The kernel walks `0..universe`, and a `HirNodeId` is program-global while
/// a seal covers one function body — indexing the mask by raw id would size
/// it to the whole program per body. Interning the handful of nodes the edges
/// actually name keeps the universe the size of the problem.
///
/// Building this index once is also what removes the quadratic cost: a seal
/// that re-tests every recorded reassignment each round re-reads saturated
/// edges forever, where an adjacency visits each node once.
#[derive(Default)]
struct EdgeIndex {
    index: HashMap<Node, u32>,
    nodes: Vec<Node>,
    succ: Vec<Vec<u32>>,
}

impl EdgeIndex {
    /// The dense id of `node`, minting one on first sight.
    fn intern(&mut self, node: Node) -> u32 {
        if let Some(&id) = self.index.get(&node) {
            return id;
        }
        let id = self.nodes.len() as u32;
        self.index.insert(node, id);
        self.nodes.push(node);
        self.succ.push(Vec::new());
        id
    }

    /// Record `from → to`, interning both ends.
    fn edge(&mut self, from: Node, to: Node) {
        let f = self.intern(from);
        let t = self.intern(to);
        if let Some(list) = self.succ.get_mut(f as usize) {
            list.push(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{LocalId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::{HirAllocation, HirExpr, HirExprKind};
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use axle_sema_facts::ownership::retention::OwnershipFacts;

    use super::*;

    fn alloc_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: TypeId::new(1),
                args: Vec::new(),
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        )
    }

    /// `let l<slot> = new T()@node;` — the shape `OriginMap` records.
    fn decl(slot: u32, node: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(slot),
                name: format!("l{slot}"),
                ty: HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
                init: Some(alloc_expr(node)),
                mutability: Default::default(),
            }),
            Span::dummy(),
        )
    }

    /// A map over `stmts`, reading calls through the facts of an empty
    /// program: no fixture here binds a call result.
    fn origins_of(stmts: Vec<HirStmt>) -> OriginMap<'static> {
        let facts = Box::leak(Box::new(OwnershipFacts::build(&HirProgram::new())));
        OriginMap::build(
            &HirBlock::new(stmts, Span::dummy()),
            super::super::OriginVariants::HeapOnly,
            facts,
        )
    }

    /// The exact divergence the two hand-rolled seals had: `p`'s slot is
    /// already escaping when the alias edge `q = p` is reconciled, so a seal
    /// that only escapes the source's origin on a *fresh* slot insertion
    /// never escapes `p`'s allocation at all.
    #[test]
    fn test_seal_escapes_the_alias_source_origin_when_the_slot_was_already_marked() {
        let origins = origins_of(vec![decl(0, 10), decl(1, 11)]);
        let reassigns = vec![(LocalId::new(1), ReassignSource::Alias(LocalId::new(0)))];
        let escaped = seal(SealPlan {
            // Both slots already escape: `p` (slot 0) was read out somewhere
            // else before the alias edge is followed.
            escaped_locals: HashSet::from([LocalId::new(0), LocalId::new(1)]),
            escaped_allocs: HashSet::new(),
            reassigns: &reassigns,
            origins: &origins,
        });
        assert!(
            escaped.contains(&HirNodeId::new(10)),
            "the alias source's own origin must escape whether or not its slot was newly marked"
        );
    }

    #[test]
    fn test_seal_propagates_through_a_transitive_alias_chain() {
        // `q = p; r = q;` with only `r` read out: escape must reach `p`'s
        // allocation two hops back.
        let origins = origins_of(vec![decl(0, 10), decl(1, 11), decl(2, 12)]);
        let reassigns = vec![
            (LocalId::new(1), ReassignSource::Alias(LocalId::new(0))),
            (LocalId::new(2), ReassignSource::Alias(LocalId::new(1))),
        ];
        let escaped = seal(SealPlan {
            escaped_locals: HashSet::from([LocalId::new(2)]),
            escaped_allocs: HashSet::new(),
            reassigns: &reassigns,
            origins: &origins,
        });
        assert!(escaped.contains(&HirNodeId::new(10)));
        assert!(escaped.contains(&HirNodeId::new(11)));
    }

    #[test]
    fn test_seal_leaves_a_non_escaping_slot_alone() {
        // The error case: nothing was read out, so no reassignment edge may
        // fire and the allocation stays promotable.
        let origins = origins_of(vec![decl(0, 10), decl(1, 11)]);
        let reassigns = vec![(LocalId::new(1), ReassignSource::Origin(HirNodeId::new(20)))];
        let escaped = seal(SealPlan {
            escaped_locals: HashSet::new(),
            escaped_allocs: HashSet::new(),
            reassigns: &reassigns,
            origins: &origins,
        });
        assert!(escaped.is_empty());
    }

    #[test]
    fn test_seal_is_order_independent() {
        // A cyclic alias pair (`q = p; p = q;`) reconciled from either edge
        // order must reach the same set — the property a rescanning loop's
        // result silently depended on.
        let origins = origins_of(vec![decl(0, 10), decl(1, 11)]);
        let forward = [
            (LocalId::new(1), ReassignSource::Alias(LocalId::new(0))),
            (LocalId::new(0), ReassignSource::Alias(LocalId::new(1))),
        ];
        let backward = [
            (LocalId::new(0), ReassignSource::Alias(LocalId::new(1))),
            (LocalId::new(1), ReassignSource::Alias(LocalId::new(0))),
        ];
        let run = |edges: &[(LocalId, ReassignSource)]| {
            seal(SealPlan {
                escaped_locals: HashSet::from([LocalId::new(1)]),
                escaped_allocs: HashSet::new(),
                reassigns: edges,
                origins: &origins,
            })
        };
        assert_eq!(run(&forward[..]), run(&backward[..]));
        assert_eq!(
            run(&forward[..]),
            HashSet::from([HirNodeId::new(10), HirNodeId::new(11)])
        );
    }

    #[test]
    fn test_seal_carries_an_already_escaping_alloc_through() {
        // An allocation with no edge of its own is not walked, so it must be
        // carried into the result rather than dropped.
        let origins = origins_of(Vec::new());
        let escaped = seal(SealPlan {
            escaped_locals: HashSet::new(),
            escaped_allocs: HashSet::from([HirNodeId::new(7)]),
            reassigns: &[],
            origins: &origins,
        });
        assert_eq!(escaped, HashSet::from([HirNodeId::new(7)]));
    }

    /// A value stored into an escaping slot is the allocation that escapes, even
    /// when the store is a fresh `new T()` and the slot has no `let` origin.
    #[test]
    fn test_seal_fresh_store_into_an_escaping_slot_escapes_its_allocation() {
        let origins = origins_of(Vec::new());
        let reassigns = vec![(LocalId::new(1), ReassignSource::Origin(HirNodeId::new(20)))];
        let escaped = seal(SealPlan {
            escaped_locals: HashSet::from([LocalId::new(1)]),
            escaped_allocs: HashSet::new(),
            reassigns: &reassigns,
            origins: &origins,
        });
        assert_eq!(escaped, HashSet::from([HirNodeId::new(20)]));
    }

    /// The edges run from the receiving slot to its source, not the other way: an
    /// escaping alias source does not drag the slot that copied it into escape.
    /// A reversed edge would instead escape the source's own origin here.
    #[test]
    fn test_seal_escape_does_not_flow_from_a_source_back_to_its_copy() {
        let origins = origins_of(vec![decl(0, 10), decl(1, 11)]);
        let reassigns = vec![(LocalId::new(1), ReassignSource::Alias(LocalId::new(0)))];
        let escaped = seal(SealPlan {
            escaped_locals: HashSet::from([LocalId::new(0)]),
            escaped_allocs: HashSet::new(),
            reassigns: &reassigns,
            origins: &origins,
        });
        assert!(
            escaped.is_empty(),
            "only the receiving slot's targets may escape; got {escaped:?}"
        );
    }

    /// An allocation at the far end of a three-slot alias chain escapes, reached
    /// through the reassignment edges alone.
    #[test]
    fn test_seal_chain_ending_in_a_fresh_store_escapes_that_allocation() {
        let origins = origins_of(vec![decl(0, 40)]);
        let reassigns = vec![
            (LocalId::new(1), ReassignSource::Alias(LocalId::new(0))),
            (LocalId::new(2), ReassignSource::Alias(LocalId::new(1))),
            (LocalId::new(0), ReassignSource::Origin(HirNodeId::new(41))),
        ];
        let escaped = seal(SealPlan {
            escaped_locals: HashSet::from([LocalId::new(2)]),
            escaped_allocs: HashSet::new(),
            reassigns: &reassigns,
            origins: &origins,
        });
        assert!(escaped.contains(&HirNodeId::new(41)));
        assert!(escaped.contains(&HirNodeId::new(40)));
    }

    /// Allocations the walk already proved escaping are kept alongside the ones
    /// the fixpoint reaches, not replaced by them.
    #[test]
    fn test_seal_keeps_a_pre_escaped_alloc_beside_the_reached_ones() {
        let origins = origins_of(Vec::new());
        let reassigns = vec![(LocalId::new(1), ReassignSource::Origin(HirNodeId::new(20)))];
        let escaped = seal(SealPlan {
            escaped_locals: HashSet::from([LocalId::new(1)]),
            escaped_allocs: HashSet::from([HirNodeId::new(7)]),
            reassigns: &reassigns,
            origins: &origins,
        });
        assert_eq!(
            escaped,
            HashSet::from([HirNodeId::new(7), HirNodeId::new(20)])
        );
    }
}

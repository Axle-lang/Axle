//! The entry of the frame-escape walk: run it, seal the reassignments, then
//! close the escape over the container edges.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::HirVisit;
use axle_hir::{HirBlock, HirNodeId, LocalId};

use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow;

use super::walker::FrameWalker;
use crate::hir_passes::memory::escape::seal::{seal, ReassignSource, SealPlan};
use crate::hir_passes::memory::escape::{OriginMap, OriginVariants};

/// What the frame-escape walk learns about a body's allocations.
pub(in crate::hir_passes::memory::escape::arena) struct FrameEscape {
    /// The allocations that escape the **function**: never arena-eligible.
    pub(in crate::hir_passes::memory::escape::arena) escaped: HashSet<HirNodeId>,
    /// The allocations a local holds that the body reassigns, or that a
    /// reassignment hands to one: their release may fall at the store that
    /// supersedes them rather than at a scope exit.
    pub(in crate::hir_passes::memory::escape::arena) released_at_overwrite: HashSet<HirNodeId>,
}

/// Collect the `HirNodeId`s of the allocs that escape the **function**. Allocs
/// whose only escape positions are scope-local (held by a non-frame-escaping
/// container) end up outside the set, making them eligible for arena promotion.
///
/// `child_hosts` are the inlined containers whose owned children the arena takes
/// with them: a child stored through one is tied to the container's escape.
pub(in crate::hir_passes::memory::escape::arena) fn collect_frame_escape(
    block: &HirBlock,
    facts: &OwnershipFacts,
    child_hosts: &HashSet<LocalId>,
) -> FrameEscape {
    let local_origins = OriginMap::build(block, OriginVariants::AllFour);
    let mut walker = FrameWalker::new(&local_origins, facts, child_hosts);
    walker.visit_block(block);
    let FrameWalker {
        direct,
        held_by_alloc,
        held_by_local,
        escaped_local_slots,
        reassigns,
        ..
    } = walker;
    // Reconcile reassignment-laundered values into the seed set before the
    // container-edge fixpoint propagates from them. The rule and the fixpoint
    // are the stack stage's, shared verbatim — the two stages guard the same
    // invariant and must not drift apart on it.
    let seeds = seal(SealPlan {
        escaped_locals: escaped_local_slots,
        escaped_allocs: direct,
        reassigns: &reassigns,
        origins: &local_origins,
    });
    FrameEscape {
        escaped: close_over_container_edges(seeds, &held_by_alloc, &held_by_local, &local_origins),
        released_at_overwrite: released_at_overwrite(&reassigns, &local_origins),
    }
}

/// The allocations a reassignment can supersede: every origin of a reassigned
/// local, and every allocation a reassignment stores into one.
///
/// Over-approximate on purpose: the last value stored is released at scope
/// exit, not at an overwrite, and is in the set all the same. The set only
/// keeps a class with a user `drop()` off the arena, so an extra member costs
/// an arena site, never a release.
fn released_at_overwrite(
    reassigns: &[(LocalId, ReassignSource)],
    origins: &OriginMap,
) -> HashSet<HirNodeId> {
    reassigns
        .iter()
        .flat_map(|(target, source)| {
            let stored: Vec<HirNodeId> = match source {
                ReassignSource::Origin(node) => vec![*node],
                ReassignSource::Alias(local) => origins.origins_of_local(*local).to_vec(),
            };
            origins
                .origins_of_local(*target)
                .iter()
                .copied()
                .chain(stored)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The least set reachable from `seeds` through the container edges.
///
/// A frame node's successors are the children it holds directly
/// (`held_by_alloc`) plus — when it is the origin of a local — the children that
/// local holds (`held_by_local`). A reverse `origin → locals` index lets a node
/// resolve the second edge kind without re-scanning every local per round.
fn close_over_container_edges(
    seeds: HashSet<HirNodeId>,
    held_by_alloc: &HashMap<HirNodeId, Vec<HirNodeId>>,
    held_by_local: &HashMap<LocalId, Vec<HirNodeId>>,
    origins: &OriginMap,
) -> HashSet<HirNodeId> {
    let mut origin_to_locals: HashMap<HirNodeId, Vec<LocalId>> = HashMap::new();
    for (local, origin) in origins.iter_locals() {
        origin_to_locals.entry(origin).or_default().push(local);
    }
    dataflow::propagate(seeds.iter().map(|n| n.0), |n| {
        let node = HirNodeId::from(n);
        let held_directly = held_by_alloc.get(&node).into_iter().flatten();
        let held_through_locals = origin_to_locals
            .get(&node)
            .into_iter()
            .flatten()
            .filter_map(|local| held_by_local.get(local))
            .flatten();
        held_directly
            .chain(held_through_locals)
            .map(|child| child.0)
            .collect::<Vec<u32>>()
    })
    .into_iter()
    .map(HirNodeId::from)
    .collect()
}

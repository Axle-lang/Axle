//! The entry of the frame-escape walk: run it, seal the reassignments, then
//! close the escape over the container edges. A superseded value is not an
//! escape: it shares the tier of the slot's other values, and the rewind that
//! drains the slot's last value drains it too.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::stmt::HirBlock;
use axle_hir::visitor::HirVisit;

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow;

use super::route::EscapeRoute;
use super::walker::FrameWalker;
use crate::hir_passes::memory::escape::seal::{seal, SealPlan};
use crate::hir_passes::memory::escape::{OriginMap, OriginVariants};

/// Collect the `HirNodeId`s of the allocs that escape the **function**, each
/// with its route: never arena-eligible. Allocs whose only escape positions are
/// scope-local (held by a non-frame-escaping container) end up outside the map,
/// making them eligible for arena promotion.
///
/// An allocation found in an escape position keeps that position's route; one
/// that escapes only through the seal escapes as reassigned into an escaping
/// name, and one reached only through a container edge as held by it.
///
/// `child_hosts` are the inlined containers whose owned children the arena takes
/// with them: a child stored through one is tied to the container's escape.
pub(in crate::hir_passes::memory::escape::arena) fn collect_frame_escape(
    block: &HirBlock,
    facts: &OwnershipFacts,
    child_hosts: &HashSet<LocalId>,
) -> HashMap<HirNodeId, EscapeRoute> {
    let local_origins = OriginMap::build(block, OriginVariants::AllFour, facts);
    let mut walker = FrameWalker::new(&local_origins, facts, child_hosts);
    walker.visit_block(block);
    let FrameWalker {
        direct,
        held_by_alloc,
        held_by_local,
        mut escaped_local_slots,
        reassigns,
        ..
    } = walker;
    let direct_nodes: HashSet<HirNodeId> = direct.keys().copied().collect();
    escaped_local_slots.extend(slots_declared_from_an_escape(&direct_nodes, &local_origins));
    // Reconcile reassignment-laundered values into the seed set before the
    // container-edge fixpoint propagates from them. The rule and the fixpoint
    // are the stack stage's, shared verbatim — the two stages guard the same
    // invariant and must not drift apart on it.
    let seeds = seal(SealPlan {
        escaped_locals: escaped_local_slots,
        escaped_allocs: direct_nodes,
        reassigns: &reassigns,
        origins: &local_origins,
    });
    let sealed = seeds.clone();
    close_over_container_edges(seeds, &held_by_alloc, &held_by_local, &local_origins)
        .into_iter()
        .map(|node| {
            let route = match (direct.get(&node), sealed.contains(&node)) {
                (Some(route), _) => *route,
                (None, true) => EscapeRoute::ReassignedIntoAnEscapingName,
                (None, false) => EscapeRoute::HeldByAnEscapingContainer,
            };
            (node, route)
        })
        .collect()
}

/// The locals whose declaration binds an allocation that escapes by its own
/// position — an arm of a branching initialiser, a constructor that parks its
/// object — rather than through a read of the local.
///
/// Such a slot is released by the frame as a heap value, so every value later
/// reassigned into it must stay on the heap too: an arena value there would be
/// handed to the frame's release, which frees a block the rewind owns.
fn slots_declared_from_an_escape(
    escaped_allocs: &HashSet<HirNodeId>,
    origins: &OriginMap,
) -> Vec<LocalId> {
    origins
        .iter_locals()
        .filter(|(_, origin)| escaped_allocs.contains(origin))
        .map(|(local, _)| local)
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

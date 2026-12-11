//! The doors of the escape walk: one run over a body, answered as the sets the
//! stamp reads.
//!
//! Entry: a body with the fields its returns take out of a holder
//! ([`EscapeBody`]), and the door that says who holds a call argument once the
//! call returns ([`CallMoves`], the one `drop_insertion` files its releases
//! from). Exit: the sealed sets, with the alias fixpoint of
//! [`super::super::seal`] already applied. The walk is
//! read-only and runs once per question, so asking a second one — what escapes
//! for a reason other than a launch — costs a second pass and shares nothing.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, TypeId};

use axle_hir::stmt::HirBlock;
use axle_hir::visitor::HirVisit;

use super::EscapeCollector;
use crate::hir_passes::memory::drop_insertion::{CallMoves, TakenFields};
use crate::hir_passes::memory::escape::seal::{seal, SealPlan};
use crate::hir_passes::memory::escape::{OriginMap, OriginVariants};

/// What the escape walk learns about a body's allocations: two facts, read by
/// two consumers.
pub(in crate::hir_passes::memory::escape) struct EscapeSets {
    /// The allocations a reference to which survives the frame's hold on
    /// them: their release belongs to whoever they escaped to.
    pub(in crate::hir_passes::memory::escape) escapes: HashSet<HirNodeId>,
    /// The allocations kept off the stack although the frame still owns
    /// them: a frame slot would be reused while they are read, or torn down
    /// once over values released one by one.
    pub(in crate::hir_passes::memory::escape) off_the_stack: HashSet<HirNodeId>,
}

/// Whether a launch argument counts as an escape in a walk.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_passes::memory::escape) enum LaunchArguments {
    /// The task outlives the statement, so what it is handed escapes.
    Escape,
    /// The launch is read as a borrow, to ask what escapes for another reason.
    Ignored,
}

/// Run a read-only escape walk on `block` and return which `HeapAlloc` nodes
/// escape and which only stay off the stack.
///
/// `torn_down` names the classes whose objects run a destructor when they die.
pub(in crate::hir_passes::memory::escape) fn collect_escaped_block(
    body: EscapeBody<'_>,
    calls: CallMoves<'_>,
    torn_down: &HashSet<TypeId>,
) -> EscapeSets {
    collect_escaped_block_with(body, calls, torn_down, LaunchArguments::Escape)
}

/// The allocations that escape for a reason other than a launch.
///
/// An allocation in [`EscapeSets::escapes`] and not in this set escapes only
/// through the tasks launched on it: the set a frame that awaits every one of
/// them may still release.
pub(in crate::hir_passes::memory::escape) fn escapes_beyond_launches(
    body: EscapeBody<'_>,
    calls: CallMoves<'_>,
    torn_down: &HashSet<TypeId>,
) -> HashSet<HirNodeId> {
    collect_escaped_block_with(body, calls, torn_down, LaunchArguments::Ignored).escapes
}

/// One body the escape walk reads, with the fields its returns take out of a
/// holder the body releases. A lambda's are none: its returns are read as
/// escaping whatever they reach.
#[derive(Clone, Copy)]
pub(in crate::hir_passes::memory::escape) struct EscapeBody<'a> {
    /// The statements walked.
    pub(in crate::hir_passes::memory::escape) block: &'a HirBlock,
    /// The fields a `return` of the body hands out of their holder.
    pub(in crate::hir_passes::memory::escape) taken: &'a TakenFields,
}

fn collect_escaped_block_with(
    body: EscapeBody<'_>,
    calls: CallMoves<'_>,
    torn_down: &HashSet<TypeId>,
    launches: LaunchArguments,
) -> EscapeSets {
    let local_origins = OriginMap::build(body.block, OriginVariants::HeapOnly, calls.facts);
    let mut collector = EscapeCollector {
        escaped: HashSet::new(),
        escaped_locals: HashSet::new(),
        pinned: HashSet::new(),
        pinned_locals: HashSet::new(),
        reassigns: Vec::new(),
        loop_depth: 0,
        decl_loop_depth: HashMap::new(),
        awaited_in_place: HashSet::new(),
        facts: calls.facts,
        calls,
        torn_down,
        taken: body.taken,
        local_origins: &local_origins,
        launches,
    };
    collector.visit_block(body.block);
    let escapes = seal(SealPlan {
        escaped_locals: collector.escaped_locals,
        escaped_allocs: collector.escaped,
        reassigns: &collector.reassigns,
        origins: &local_origins,
    });
    let pinned = seal(SealPlan {
        escaped_locals: collector.pinned_locals,
        escaped_allocs: collector.pinned,
        reassigns: &collector.reassigns,
        origins: &local_origins,
    });
    EscapeSets {
        off_the_stack: pinned.difference(&escapes).copied().collect(),
        escapes,
    }
}

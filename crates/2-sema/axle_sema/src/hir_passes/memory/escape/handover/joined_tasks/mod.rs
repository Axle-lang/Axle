//! The frame's release of an object it launched tasks on and awaits.
//!
//! An allocation whose only escape is a launch is released by nobody: the
//! launching frame cannot free it under a task that may still read it, and the
//! task releases only what the handover stamp gave it. When the frame awaits
//! every task launched on the object on every path to its exits, the frame may
//! release it after all of them — and that is the verdict this module writes,
//! [`AllocEscape::EscapesToJoinedTasks`].
//!
//! Entry: a body whose launch handovers are written, in a function whose
//! allocations carry [`AllocEscape::Escapes`] where the escape walk found one.
//! Exit: an allocation is promoted only when all of the following hold, and
//! each refusal leaves it as it was (a leak, never a second release).
//!
//! * It is the bare initialiser of a local never reassigned or address-taken,
//!   and the escape walk finds no escape of it that is not a launch
//!   (`collector::escapes_beyond_launches`).
//! * Every launch that names the local, directly or through a field, is a
//!   pooled task whose future a `let` holds, and the task only borrows its
//!   arguments ([`TaskHold::Borrows`]). No launch names an alias of it.
//! * On every path to a normal exit of the body, each of those tasks has been
//!   awaited by a plain `await` of its future, none was launched again while
//!   still running, and the future was never rebound
//!   ([`axle_sema_kernel::dataflow::pending`]). `.timeout(ms)` and `isAlive()`
//!   join nothing.
//!
//! A body with a `try`/`catch` is not read at all ([`flow`]). A path that
//! leaves by raising is not checked either: the release the verdict earns is
//! filed for normal exits only (`drop_insertion`), so a throw between the
//! launch and the join leaks the object instead of freeing it under a task.
//!
//! [`launches`] describes the body, [`flow`] gives it to the engine, and this
//! module decides which allocations pass and writes the stamp. It is the second
//! writer of the verdict, after the escape walk, and runs in the same row; the
//! escape promotion reads the result and keeps such an allocation on the heap.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::{
    collect_binding_writes, AllocEscape, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId,
    HirVisitMut,
};

use axle_hir_facts::cfg::descent::descend;
use axle_sema_kernel::dataflow::pending::{
    solve_pending, ObligationId, OpenObligations, PendingVerdict,
};

use super::last_use::FunctionFacts;
use crate::hir_passes::memory::escape::{OriginMap, OriginVariants};

mod flow;
mod launches;
#[cfg(test)]
mod tests;

use flow::JoinEffects;
use launches::{Launch, Survey, TaskHold};

/// Promote the allocations of `function` that every launch on them is joined
/// for, to [`AllocEscape::EscapesToJoinedTasks`].
///
/// `beyond` holds the allocations that escape for a reason other than a launch.
pub(super) fn stamp_joined_launches(
    function: &mut HirFunction,
    cx: &FunctionFacts<'_>,
    beyond: &HashSet<HirNodeId>,
) {
    if !function.is_rewritable_body() || cx.escaped_allocs.is_empty() {
        return;
    }
    let promoted = joined_allocations(&function.body, cx, beyond);
    if promoted.is_empty() {
        return;
    }
    Promote {
        promoted: &promoted,
    }
    .visit_block(&mut function.body);
}

/// The allocations of `body` whose launches are all awaited at every exit.
fn joined_allocations(
    body: &HirBlock,
    cx: &FunctionFacts<'_>,
    beyond: &HashSet<HirNodeId>,
) -> HashSet<HirNodeId> {
    let survey = Survey::of(body, cx);
    let origins = OriginMap::build(body, OriginVariants::HeapOnly);
    let candidates = candidates(&survey, &origins, beyond);
    if candidates.is_empty() {
        return HashSet::new();
    }
    let rebound = collect_binding_writes(body).locals;
    let mut opened_by = HashMap::new();
    let mut settled_by_awaiting = HashMap::new();
    for (index, launch) in survey.launches.iter().enumerate() {
        let Some(future) = launch.joinable_future() else {
            continue;
        };
        let obligation = ObligationId(index as u32);
        opened_by.insert(launch.node, obligation);
        if !rebound.contains(&future) {
            settled_by_awaiting.insert(future, obligation);
        }
    }
    let mut effects = JoinEffects {
        opened_by: &opened_by,
        settled_by_awaiting: &settled_by_awaiting,
    };
    let Some(cfg) = descend(body, &mut effects) else {
        return HashSet::new();
    };
    let Ok(flow) = solve_pending(&cfg) else {
        return HashSet::new();
    };
    candidates
        .into_iter()
        .filter(|candidate| {
            let Some(owed) = OpenObligations::of(&candidate.launches) else {
                return false;
            };
            flow.verdict(&owed) == PendingVerdict::SettledAtEveryExit
        })
        .map(|candidate| candidate.allocation)
        .collect()
}

/// An allocation every launch on which is joinable, with the obligations those
/// launches open.
struct Candidate {
    allocation: HirNodeId,
    launches: Vec<ObligationId>,
}

/// The allocations that pass every check but the flow one.
fn candidates(survey: &Survey, origins: &OriginMap, beyond: &HashSet<HirNodeId>) -> Vec<Candidate> {
    let mut found = Vec::new();
    for (local, allocation) in &survey.allocations {
        if beyond.contains(allocation) {
            continue;
        }
        let touching: Vec<(usize, &Launch)> = survey
            .launches
            .iter()
            .enumerate()
            .filter(|(_, launch)| launch.named.contains(local))
            .collect();
        let every_launch_is_joinable = touching.iter().all(|(_, launch)| {
            launch.joinable_future().is_some() && launch.hold == TaskHold::Borrows
        });
        let alias_is_launched = survey.launches.iter().any(|launch| {
            launch.named.iter().any(|named| {
                named != local && origins.origins_of_local(*named).contains(allocation)
            })
        });
        if touching.is_empty() || !every_launch_is_joinable || alias_is_launched {
            continue;
        }
        found.push(Candidate {
            allocation: *allocation,
            launches: touching
                .iter()
                .map(|(index, _)| ObligationId(*index as u32))
                .collect(),
        });
    }
    found
}

/// Writes the verdict on the promoted allocations.
struct Promote<'a> {
    promoted: &'a HashSet<HirNodeId>,
}

impl HirVisitMut for Promote<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if !self.promoted.contains(&expr.id) {
            return;
        }
        if let HirExprKind::HeapAlloc(alloc) = &mut expr.kind {
            alloc.set_escape(AllocEscape::EscapesToJoinedTasks);
        }
    }
}

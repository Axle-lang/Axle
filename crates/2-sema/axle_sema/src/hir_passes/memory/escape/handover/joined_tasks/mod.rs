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
//!   pooled task whose future a `let` holds, and the task only borrows the
//!   argument that carries it (`TaskHold::Borrows`). No launch names an alias
//!   of it.
//! * On every path to a normal exit of the body, each of those tasks has been
//!   awaited by a plain `await` of its future, none was launched again while
//!   still running, and the future was never rebound
//!   ([`axle_sema_kernel::dataflow::pending`]). `.timeout(ms)` and `isAlive()`
//!   join nothing.
//!
//! The same proof, asked of a reassigned local, stamps
//! [`LaunchJoins::AwaitedAtEveryNormalExit`] on it: every launch that reads the
//! local is joined, so the value a reassignment displaces may be released once
//! the awaits have run. Which stores displace a value the local alone holds is
//! the reclaim proof's question, asked in `drop_insertion`.
//!
//! A body with a `try`/`catch` is not read at all ([`flow`]). A path that
//! leaves by raising is not checked either: the release the verdict earns is
//! filed for normal exits only (`drop_insertion`), so a throw between the
//! launch and the join leaks the object instead of freeing it under a task.
//!
//! [`launches`] describes the body, [`flow`] gives it to the engine, and this
//! module decides which allocations and locals pass and writes the stamps. It is
//! the second writer of the verdict, after the escape walk, and runs in the same
//! row; the escape promotion reads the result and keeps such an allocation on
//! the heap.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::{
    collect_binding_writes, AllocEscape, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId,
    HirVisitMut, LaunchJoins, LocalId,
};

use axle_hir_facts::cfg::descent::descend;
use axle_sema_kernel::dataflow::pending::{
    solve_pending, ObligationId, OpenObligations, PendingFlow, PendingVerdict,
};

use super::last_use::FunctionFacts;
use crate::hir_passes::memory::escape::{OriginMap, OriginVariants};

mod flow;
mod launches;
#[cfg(test)]
mod tests;

use flow::JoinEffects;
use launches::Survey;

/// Promote the allocations of `function` that every launch on them is joined
/// for, to [`AllocEscape::EscapesToJoinedTasks`], and stamp the reassigned
/// locals whose launches are all joined ([`LaunchJoins`]).
///
/// `beyond` holds the allocations that escape for a reason other than a launch.
pub(super) fn stamp_joined_launches(
    function: &mut HirFunction,
    cx: &FunctionFacts<'_>,
    beyond: &HashSet<HirNodeId>,
) {
    if !function.is_rewritable_body() {
        return;
    }
    let verdicts = joined_launches(&function.body, cx, beyond);
    if !verdicts.allocations.is_empty() {
        Promote {
            promoted: &verdicts.allocations,
        }
        .visit_block(&mut function.body);
    }
    for local in function.locals.iter_mut() {
        if verdicts.locals.contains(&local.id) {
            local.set_launch_joins(LaunchJoins::AwaitedAtEveryNormalExit);
        }
    }
}

/// What the flow proof concluded for one body.
struct JoinedLaunches {
    /// The allocations whose launches are all awaited at every exit.
    allocations: HashSet<HirNodeId>,
    /// The reassigned locals whose launches are all awaited at every exit.
    locals: HashSet<LocalId>,
}

/// An allocation or a reassigned local every launch on which is joinable, with
/// the obligations those launches open.
struct Candidate<Subject> {
    subject: Subject,
    launches: Vec<ObligationId>,
}

/// The proof for `body`: every launch described once, the graph solved once,
/// and each candidate asked whether its launches are settled at every exit.
fn joined_launches(
    body: &HirBlock,
    cx: &FunctionFacts<'_>,
    beyond: &HashSet<HirNodeId>,
) -> JoinedLaunches {
    let none = || JoinedLaunches {
        allocations: HashSet::new(),
        locals: HashSet::new(),
    };
    let survey = Survey::of(body, cx);
    let origins = OriginMap::build(body, OriginVariants::HeapOnly, cx.tables.ownership);
    let rebound = collect_binding_writes(body).locals;
    let allocations = allocation_candidates(&survey, &origins, beyond);
    let locals = reassigned_candidates(&survey, &rebound);
    if allocations.is_empty() && locals.is_empty() {
        return none();
    }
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
        return none();
    };
    let Ok(flow) = solve_pending(&cfg) else {
        return none();
    };
    JoinedLaunches {
        allocations: settled(&flow, allocations).into_iter().collect(),
        locals: settled(&flow, locals).into_iter().collect(),
    }
}

/// The subjects of `candidates` whose obligations `flow` finds settled at every
/// exit.
fn settled<Subject>(flow: &PendingFlow, candidates: Vec<Candidate<Subject>>) -> Vec<Subject> {
    candidates
        .into_iter()
        .filter_map(|candidate| {
            let owed = OpenObligations::of(&candidate.launches)?;
            match flow.verdict(&owed) {
                PendingVerdict::SettledAtEveryExit => Some(candidate.subject),
                PendingVerdict::StillPendingAt { .. } => None,
            }
        })
        .collect()
}

/// The allocations that pass every check but the flow one.
fn allocation_candidates(
    survey: &Survey,
    origins: &OriginMap<'_>,
    beyond: &HashSet<HirNodeId>,
) -> Vec<Candidate<HirNodeId>> {
    let mut found = Vec::new();
    for (local, allocation) in &survey.allocations {
        if beyond.contains(allocation) {
            continue;
        }
        let Some(launches) = survey.joinable_obligations_on(*local) else {
            continue;
        };
        let alias_is_launched = survey.launches.iter().any(|launch| {
            launch.named.iter().any(|named| {
                named != local && origins.origins_of_local(*named).contains(allocation)
            })
        });
        if alias_is_launched {
            continue;
        }
        found.push(Candidate {
            subject: *allocation,
            launches,
        });
    }
    found
}

/// The reassigned locals every launch on which is joinable.
///
/// Whether a displaced value is the local's alone is not asked here: the
/// release of a displaced value is filed by the reclaim proof, which refuses a
/// value another name reaches.
fn reassigned_candidates(survey: &Survey, rebound: &HashSet<LocalId>) -> Vec<Candidate<LocalId>> {
    let launched: HashSet<LocalId> = survey
        .launches
        .iter()
        .flat_map(|launch| launch.named.iter().copied())
        .filter(|local| rebound.contains(local))
        .collect();
    launched
        .into_iter()
        .filter_map(|local| {
            let launches = survey.joinable_obligations_on(local)?;
            Some(Candidate {
                subject: local,
                launches,
            })
        })
        .collect()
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

//! The frame's release of an object it launched tasks on and awaits:
//! [`AllocEscape::EscapesToJoinedTasks`] on the allocation, and
//! [`LaunchJoins::AwaitedAtEveryNormalExit`] on a reassigned local.
//!
//! Entry: a body whose launch handovers are written, its allocations carrying
//! [`AllocEscape::Escapes`] where the escape walk found one. Exit: an
//! allocation whose only escapes are launches of pooled tasks a `let` holds,
//! each borrowing it and awaited on every path to a normal exit
//! ([`axle_sema_kernel::dataflow::pending`]), is promoted; every refusal leaves
//! it as it was, a leak and never a second release. The release is owed at
//! normal exits only, so a throw before the join leaks instead of freeing under
//! a task.
//!
//! [`launches`] describes the body, [`flow`] gives it to the engine (and
//! refuses a body with `try`/`catch`), and this module decides and stamps. It
//! is the second writer of the verdict, after the escape walk, in the same row.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::{AllocEscape, LaunchJoins};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::cfg::descent::descend;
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
    let rebound = body.binding_writes().locals;
    let survey = Survey::of(body, cx, &rebound);
    let origins = OriginMap::build(body, OriginVariants::HeapOnly, cx.tables.ownership);
    let allocations = allocation_candidates(&survey, &origins, beyond);
    let locals = reassigned_candidates(&survey, &rebound);
    if allocations.is_empty() && locals.is_empty() {
        return none();
    }
    let mut opened_by = HashMap::new();
    let mut settled_by_awaiting = HashMap::new();
    for launch in &survey.launches {
        let Some(future) = launch.joinable_future() else {
            continue;
        };
        opened_by.insert(launch.node, launch.obligation);
        if !rebound.contains(&future) {
            settled_by_awaiting.insert(future, launch.obligation);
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
        allocations: settled(&flow, allocations).into_iter().flatten().collect(),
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

/// The locals' allocations that pass every check but the flow one.
///
/// A local is a candidate with all its allocations or not at all: one release
/// serves whichever arm ran, so an arm left escaping beside a promoted one would
/// give the binding two owners.
fn allocation_candidates(
    survey: &Survey,
    origins: &OriginMap<'_>,
    beyond: &HashSet<HirNodeId>,
) -> Vec<Candidate<Vec<HirNodeId>>> {
    let mut found = Vec::new();
    for (local, allocations) in &survey.allocations {
        if allocations
            .iter()
            .any(|allocation| beyond.contains(allocation))
        {
            continue;
        }
        let Some(launches) = survey.joinable_obligations_on(*local) else {
            continue;
        };
        let alias_is_launched = survey.launches.iter().any(|launch| {
            launch.named.iter().any(|named| {
                named != local
                    && allocations
                        .iter()
                        .any(|allocation| origins.origins_of_local(*named).contains(allocation))
            })
        });
        if alias_is_launched {
            continue;
        }
        found.push(Candidate {
            subject: allocations.clone(),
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

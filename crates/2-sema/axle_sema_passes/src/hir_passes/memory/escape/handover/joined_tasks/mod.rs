//! The frame's release of a value it launched tasks on and awaits:
//! [`AllocEscape::EscapesToJoinedTasks`] on an object's allocation, and
//! `LaunchJoins::AwaitedAtEveryNormalExit` on a reassigned local or on the one
//! name of a stdlib handle.
//!
//! Entry: a body whose launch handovers are written, its allocations carrying
//! [`AllocEscape::Escapes`] where the escape walk found one. Exit: an
//! allocation whose only escapes are launches of pooled tasks, each borrowing it
//! and awaited, on the spot or on every path to a normal exit
//! ([`axle_sema_kernel::dataflow::pending`]), is promoted; every refusal leaves
//! it as it was, a leak and never a second release. The release is owed at
//! normal exits only, so a throw before the join leaks instead of freeing under
//! a task.
//!
//! A value of any other kind (an array, what a call handed back) is the frame's to release
//! already, and only its name says which exits may:
//!
//! ```text
//!  a task on it may run ...            the stamp                    released
//!  at no raise, at no normal exit      none                         at every exit
//!  at a raise, at no normal exit       AwaitedAtEveryNormalExit     at the normal exits
//!  past a deadline the frame survives  MayOutliveTheFrame           nowhere
//!  past the frame, on an owner the     MayOutliveTheFrame           nowhere
//!  source gave no name to
//! ```
//!
//! [`launches`] describes the body, [`candidates`] says what to ask of it, [`flow`] gives it
//! to the engine, and this module stamps the answers. It is the second writer of the
//! verdict, after the escape walk, in the same row.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::{AllocEscape, LocalRole, Reach};

use axle_hir::expr::{ArgHandover, HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::HirFunction;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::walk_hir_expr_mut;
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::cfg::descent::descend;
use axle_sema_kernel::dataflow::pending::{solve_pending, PendingFlow};

use super::last_use::FunctionFacts;
use crate::hir_passes::memory::escape::{OriginMap, OriginVariants};

mod candidates;
mod flow;
mod launches;
#[cfg(test)]
mod tests;

use candidates::{Candidates, JoinedLaunches, LentValues};
use flow::JoinEffects;
use launches::Survey;

/// Promote the allocations of `function` that every launch on them is joined
/// for, to [`AllocEscape::EscapesToJoinedTasks`], and stamp every local a task may read
/// past a raise (`LaunchJoins`). A joined handle was only lent, so its launches say so.
///
/// `beyond` holds the allocations that escape for a reason other than a launch.
///
/// A body that will run as a machine is read like any other: the escape passes
/// run before it is cut at its waits, so its order is still the source's.
pub(super) fn stamp_joined_launches(
    function: &mut HirFunction,
    cx: &FunctionFacts<'_>,
    beyond: &HashSet<HirNodeId>,
) {
    let decided_elsewhere =
        function.is_native || function.carried_body || function.reach != Reach::Reached;
    if decided_elsewhere {
        return;
    }
    let verdicts = joined_launches(function, cx, beyond);
    if !verdicts.allocations.is_empty() || !verdicts.handles.is_empty() {
        Promote {
            allocations: &verdicts.allocations,
            handles: &verdicts.handles,
        }
        .visit_block(&mut function.body);
    }
    for local in function.locals.iter_mut() {
        if let Some(joins) = verdicts.locals.get(&local.id) {
            local.set_launch_joins(*joins);
        }
    }
}

/// The proof for the body of `function`: every launch described once, the graph
/// solved once, and each candidate asked whether its launches are settled at
/// every exit.
fn joined_launches(
    function: &HirFunction,
    cx: &FunctionFacts<'_>,
    beyond: &HashSet<HirNodeId>,
) -> JoinedLaunches {
    let body = &function.body;
    let rebound = body.binding_writes().locals;
    let survey = Survey::of(body, cx, &rebound);
    let origins = OriginMap::build(body, OriginVariants::HeapOnly, cx.tables.ownership);
    let lent = LentValues {
        survey: &survey,
        origins: &origins,
        rebound: &rebound,
        beyond,
        unnamed_owners: &function.locals_in_role(LocalRole::LaunchedOwner),
    };
    let candidates = lent.candidates();
    let flow = match candidates.owners.is_empty() {
        true => None,
        false => solve_joins(body, &survey, &rebound, &candidates),
    };
    let mut joined = match flow {
        Some(flow) => candidates.settled_by(&flow),
        None => candidates.unsolved(),
    };
    let made = survey.made_for_a_timed_wait.into_iter();
    joined
        .allocations
        .extend(made.filter(|object| !beyond.contains(object)));
    joined
}

/// Which launches of `body` are still pending at each exit, or `None` for a body
/// the engine refuses.
fn solve_joins(
    body: &HirBlock,
    survey: &Survey,
    rebound: &HashSet<LocalId>,
    candidates: &Candidates,
) -> Option<PendingFlow> {
    let launches = survey.launches.iter();
    let named = launches.filter_map(|launch| Some((launch.awaited_future()?, launch.obligation)));
    let mut effects = JoinEffects {
        launches: survey.launches.iter().map(|l| (l.node, l)).collect(),
        settled_by_awaiting: named
            .filter(|(future, _)| !rebound.contains(future))
            .collect(),
        lent_by_task: candidates.lent_by_task(),
        rebound,
        left_by_blocks: HashMap::new(),
    };
    let cfg = descend(body, &mut effects)?;
    solve_pending(&cfg).ok()
}

/// Writes the verdict on the promoted allocations and on the launches of the
/// joined handles.
struct Promote<'a> {
    allocations: &'a HashSet<HirNodeId>,
    handles: &'a HashSet<LocalId>,
}

impl Promote<'_> {
    /// Lend the task every joined handle `spawn` left open.
    fn lend_handles(&self, spawn: &mut HirSpawn) {
        let handover = spawn
            .launch_args()
            .iter()
            .enumerate()
            .map(
                |(index, arg)| match (spawn.arg_handover(index), &arg.kind) {
                    (ArgHandover::Abandoned, HirExprKind::Local(local))
                        if self.handles.contains(local) =>
                    {
                        ArgHandover::Lent
                    }
                    (kept, _) => kept.clone(),
                },
            )
            .collect();
        spawn.set_handover(handover);
    }
}

impl HirVisitMut for Promote<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let promoted = self.allocations.contains(&expr.id);
        if let HirExprKind::Spawn(spawn) = &mut expr.kind {
            self.lend_handles(spawn);
        }
        if let (HirExprKind::HeapAlloc(alloc), true) = (&mut expr.kind, promoted) {
            alloc.set_escape(AllocEscape::EscapesToJoinedTasks);
        }
    }
}

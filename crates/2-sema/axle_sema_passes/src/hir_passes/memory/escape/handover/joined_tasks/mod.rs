//! The frame's release of a value it launched tasks on and awaits:
//! [`AllocEscape::EscapesToJoinedTasks`] on an object's allocation, and
//! [`LaunchJoins::AwaitedAtEveryNormalExit`] on a reassigned local or on the one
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
//! [`launches`] describes the body, [`flow`] gives it to the engine, and this
//! module decides and stamps. It
//! is the second writer of the verdict, after the escape walk, in the same row.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::{AllocEscape, LaunchJoins, Reach};

use axle_hir::expr::{ArgHandover, HirExpr, HirExprKind, HirSpawn};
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
use launches::{Survey, TaskHold};

/// Promote the allocations of `function` that every launch on them is joined
/// for, to [`AllocEscape::EscapesToJoinedTasks`], and stamp the reassigned
/// locals and the stdlib handles whose launches are all joined
/// ([`LaunchJoins`]). A joined handle was only lent, so its launches say so.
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
        if verdicts.locals.contains(&local.id) {
            local.set_launch_joins(LaunchJoins::AwaitedAtEveryNormalExit);
        }
    }
}

/// What the flow proof concluded for one body.
#[derive(Default)]
struct JoinedLaunches {
    /// The allocations whose launches are all awaited at every exit.
    allocations: HashSet<HirNodeId>,
    /// The locals whose launches are all awaited at every exit: those holding
    /// `allocations`, the reassigned ones and `handles`.
    locals: HashSet<LocalId>,
    /// The stdlib handles whose launches are all awaited at every exit.
    handles: HashSet<LocalId>,
}

/// A local and every allocation it may hold.
struct HeldObject {
    local: LocalId,
    allocations: Vec<HirNodeId>,
}

impl HeldObject {
    /// Whether the launches that read `local` are the only way its allocations
    /// escape: none is in `beyond`, and no launch reads one under another name.
    fn only_escapes_by_its_name(
        &self,
        survey: &Survey,
        origins: &OriginMap<'_>,
        beyond: &HashSet<HirNodeId>,
    ) -> bool {
        let is_held = |allocation: &HirNodeId| self.allocations.contains(allocation);
        let escapes_beyond = self.allocations.iter().any(|held| beyond.contains(held));
        let launched_by_another_name = survey
            .launches
            .iter()
            .flat_map(|launch| launch.named())
            .filter(|named| *named != self.local)
            .any(|named| origins.origins_of_local(named).iter().any(is_held));
        !escapes_beyond && !launched_by_another_name
    }
}

/// An object or a local every launch on which is joinable, with the obligations
/// those launches open.
struct Candidate<Subject> {
    subject: Subject,
    launches: Vec<ObligationId>,
}

/// The proof for the body of `function`: every launch described once, the graph
/// solved once, and each candidate asked whether its launches are settled at
/// every exit.
///
/// A machine's reassigned locals are left out: the temporary that keeps a
/// displaced value until the awaits would sit in the frame, whose teardown on a
/// raise would free it under a running task.
fn joined_launches(
    function: &HirFunction,
    cx: &FunctionFacts<'_>,
    beyond: &HashSet<HirNodeId>,
) -> JoinedLaunches {
    let body = &function.body;
    let rebound = body.binding_writes().locals;
    let survey = Survey::of(body, cx, &rebound);
    let origins = OriginMap::build(body, OriginVariants::HeapOnly, cx.tables.ownership);
    let candidates = Candidates {
        objects: allocation_candidates(&survey, &origins, beyond),
        reassigned: match function.is_machine() {
            true => Vec::new(),
            false => reassigned_candidates(&survey, &rebound, &origins, beyond),
        },
        handles: handle_candidates(&survey, beyond),
    };
    if candidates.is_empty() {
        return JoinedLaunches::default();
    }
    match solve_joins(body, &survey, &rebound) {
        Some(flow) => candidates.settled_by(&flow),
        None => JoinedLaunches::default(),
    }
}

/// Which launches of `body` are still pending at each exit, or `None` for a body
/// the engine refuses.
fn solve_joins(
    body: &HirBlock,
    survey: &Survey,
    rebound: &HashSet<LocalId>,
) -> Option<PendingFlow> {
    let mut opened_by = HashMap::new();
    let mut settled_by_awaiting = HashMap::new();
    for launch in &survey.launches {
        let Some(future) = launch.awaited_future() else {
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
    let cfg = descend(body, &mut effects)?;
    solve_pending(&cfg).ok()
}

/// What a body launches joinable tasks on, before the flow is asked whether
/// every one of them is awaited.
struct Candidates {
    objects: Vec<Candidate<HeldObject>>,
    reassigned: Vec<Candidate<HeldObject>>,
    handles: Vec<Candidate<HeldObject>>,
}

impl Candidates {
    fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.reassigned.is_empty() && self.handles.is_empty()
    }

    /// The candidates whose launches `flow` finds awaited at every exit.
    fn settled_by(self, flow: &PendingFlow) -> JoinedLaunches {
        let objects = settled(flow, self.objects);
        let closed = settled(flow, self.handles);
        let handles: HashSet<LocalId> = closed.iter().map(|handle| handle.local).collect();
        let reassigned = settled(flow, self.reassigned);
        let mut locals = handles.clone();
        locals.extend(objects.iter().chain(&reassigned).map(|held| held.local));
        JoinedLaunches {
            allocations: objects
                .into_iter()
                .chain(reassigned)
                .chain(closed)
                .flat_map(|object| object.allocations)
                .collect(),
            locals,
            handles,
        }
    }
}

/// The subjects of `candidates` whose obligations `flow` finds settled at every
/// exit.
fn settled<Subject>(flow: &PendingFlow, candidates: Vec<Candidate<Subject>>) -> Vec<Subject> {
    candidates
        .into_iter()
        .filter_map(|candidate| {
            let owed = OpenObligations::of(&candidate.launches);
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
) -> Vec<Candidate<HeldObject>> {
    let mut found = Vec::new();
    for (local, allocations) in &survey.allocations {
        let held = HeldObject {
            local: *local,
            allocations: allocations.clone(),
        };
        if !held.only_escapes_by_its_name(survey, origins, beyond) {
            continue;
        }
        let Some(launches) = survey.joinable_obligations_on(*local, TaskHold::Borrows) else {
            continue;
        };
        found.push(Candidate {
            subject: held,
            launches,
        });
    }
    found
}

/// The stdlib handles every launch on which is joinable, each with the node that
/// obtained it: a `new` is an allocation like an object's, and one that escapes
/// `beyond` its launches is somebody else's to close.
fn handle_candidates(survey: &Survey, beyond: &HashSet<HirNodeId>) -> Vec<Candidate<HeldObject>> {
    survey
        .sole_handles()
        .filter(|(_, obtained)| !beyond.contains(obtained))
        .filter_map(|(local, obtained)| {
            let launches = survey.joinable_obligations_on(local, TaskHold::LeavesOpen)?;
            Some(Candidate {
                subject: HeldObject {
                    local,
                    allocations: vec![obtained],
                },
                launches,
            })
        })
        .collect()
}

/// The reassigned locals every launch on which is joinable, each with the
/// objects it holds over the body. A local one of whose objects escapes some
/// other way keeps its own verdict and brings no object: one release serves the
/// name, whichever object it holds at the exit.
///
/// Whether a displaced value is the local's alone is not asked here: the
/// release of a displaced value is filed by the reclaim proof, which refuses a
/// value another name reaches.
fn reassigned_candidates(
    survey: &Survey,
    rebound: &HashSet<LocalId>,
    origins: &OriginMap<'_>,
    beyond: &HashSet<HirNodeId>,
) -> Vec<Candidate<HeldObject>> {
    let launched: HashSet<LocalId> = survey
        .launches
        .iter()
        .flat_map(|launch| launch.named())
        .filter(|local| rebound.contains(local))
        .collect();
    launched
        .into_iter()
        .filter_map(|local| {
            let launches = survey.joinable_obligations_on(local, TaskHold::Borrows)?;
            let mut held = HeldObject {
                local,
                allocations: survey
                    .rebound_allocations
                    .get(&local)
                    .cloned()
                    .unwrap_or_default(),
            };
            if !held.only_escapes_by_its_name(survey, origins, beyond) {
                held.allocations.clear();
            }
            Some(Candidate {
                subject: held,
                launches,
            })
        })
        .collect()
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

//! What a body lends its tasks, and what the solved flow says of each: the values a frame
//! may release after them.
//!
//! Entry: the launches of a body ([`Survey`]) and where its allocations come from. Exit: the
//! subjects worth a question ([`Candidates`]), then the verdict on each
//! ([`JoinedLaunches`]), whether the engine answered for the body or refused it.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::LaunchJoins;

use axle_sema_kernel::dataflow::pending::{
    ObligationId, OpenObligations, PendingFlow, PendingVerdict, RaiseVerdict,
};

use super::launches::{Launch, Survey, TaskHold};
use crate::hir_passes::memory::escape::OriginMap;

/// What the flow proof concluded for one body.
#[derive(Default)]
pub(super) struct JoinedLaunches {
    /// The allocations whose launches are all awaited at every exit.
    pub(super) allocations: HashSet<HirNodeId>,
    /// What is known of the launches on each local a task may read past a raise: those
    /// holding `allocations`, the reassigned ones, `handles`, and the owners of the rest.
    pub(super) locals: HashMap<LocalId, LaunchJoins>,
    /// The stdlib handles whose launches are all awaited at every exit.
    pub(super) handles: HashSet<LocalId>,
}

impl JoinedLaunches {
    /// Give the frame what `held` names, to release once its tasks have ended.
    fn release_behind_the_tasks(&mut self, held: HeldObject) {
        self.locals
            .insert(held.local, LaunchJoins::AwaitedAtEveryNormalExit);
        self.allocations.extend(held.allocations);
    }
}

/// A local and every allocation it may hold.
pub(super) struct HeldObject {
    local: LocalId,
    allocations: Vec<HirNodeId>,
}

/// A local some launch lends a value of, whatever its storage is.
pub(super) struct LentOwner {
    local: LocalId,
    /// The launch checks accept that one of its tasks runs on past the frame: the wait for
    /// it has a deadline, or the owner has no name to refuse it by.
    may_be_left_running: bool,
}

impl LentOwner {
    /// What is said of its tasks when no flow answers. A wait nobody writes is refused by the
    /// launch checks, so a value whose tasks may not run on is awaited at a normal exit.
    fn joins_unsolved(&self) -> LaunchJoins {
        match self.may_be_left_running {
            true => LaunchJoins::MayOutliveTheFrame,
            false => LaunchJoins::AwaitedAtEveryNormalExit,
        }
    }
}

/// An object or a local every launch on which is joinable, with the obligations
/// those launches open.
pub(super) struct Candidate<Subject> {
    subject: Subject,
    launches: Vec<ObligationId>,
}

/// What is known of a body before its flow is solved: enough to say which values are worth
/// a question.
pub(super) struct LentValues<'a> {
    pub(super) survey: &'a Survey,
    pub(super) origins: &'a OriginMap<'a>,
    /// The locals that hold several objects over the body.
    pub(super) rebound: &'a HashSet<LocalId>,
    /// The allocations that escape for a reason other than a launch.
    pub(super) beyond: &'a HashSet<HirNodeId>,
    /// The owners the source gave no name to (`LocalRole::LaunchedOwner`).
    pub(super) unnamed_owners: &'a HashSet<LocalId>,
}

/// What a body launches joinable tasks on, before the flow is asked whether
/// every one of them is awaited.
pub(super) struct Candidates {
    /// Every local a joinable task may read, the subjects of the other lists among them.
    pub(super) owners: Vec<Candidate<LentOwner>>,
    objects: Vec<Candidate<HeldObject>>,
    reassigned: Vec<Candidate<HeldObject>>,
    handles: Vec<Candidate<HeldObject>>,
    /// The owners the source gave no name to that a task nothing waits for may read. No
    /// flow is asked: the task may run on past any exit.
    left_to_tasks: Vec<LocalId>,
}

impl Candidates {
    /// The locals each task was lent a value of that the frame may release after it.
    pub(super) fn lent_by_task(&self) -> HashMap<ObligationId, Vec<LocalId>> {
        let mut lent: HashMap<ObligationId, Vec<LocalId>> = HashMap::new();
        for candidate in &self.owners {
            for task in &candidate.launches {
                lent.entry(*task).or_default().push(candidate.subject.local);
            }
        }
        lent
    }

    /// The verdicts on a body the engine refuses. No object is promoted, and a value lent
    /// to a task is kept from every raise, which may come while the task runs.
    pub(super) fn unsolved(&self) -> JoinedLaunches {
        let owners = self.owners.iter().map(|owner| &owner.subject);
        let joins = owners.map(|owner| (owner.local, owner.joins_unsolved()));
        JoinedLaunches {
            locals: joins.chain(self.joins_of_the_left()).collect(),
            ..JoinedLaunches::default()
        }
    }

    /// What is known of the tasks on each owner left to them.
    fn joins_of_the_left(&self) -> impl Iterator<Item = (LocalId, LaunchJoins)> + '_ {
        let left = self.left_to_tasks.iter();
        left.map(|owner| (*owner, LaunchJoins::MayOutliveTheFrame))
    }

    /// The candidates whose launches `flow` finds awaited at every exit.
    pub(super) fn settled_by(self, flow: &PendingFlow) -> JoinedLaunches {
        let joins = self.owners.iter().filter_map(|owner| owner.joins(flow));
        let mut joined = JoinedLaunches {
            locals: joins.chain(self.joins_of_the_left()).collect(),
            ..JoinedLaunches::default()
        };
        let handles = self.handles.into_iter().filter(|h| h.is_settled_by(flow));
        for handle in handles {
            joined.handles.insert(handle.subject.local);
            joined.release_behind_the_tasks(handle.subject);
        }
        let objects = self.objects.into_iter().chain(self.reassigned);
        for object in objects.filter(|object| object.is_settled_by(flow)) {
            joined.release_behind_the_tasks(object.subject);
        }
        joined
    }
}

impl Candidate<LentOwner> {
    /// The local, with what `flow` tells of the tasks on its value.
    ///
    /// `None` when none runs past a raise. Any other task left running is one nobody
    /// awaits, which the launch checks refuse.
    fn joins(&self, flow: &PendingFlow) -> Option<(LocalId, LaunchJoins)> {
        let tasks = OpenObligations::of(&self.launches);
        let joins = match (flow.verdict(&tasks), flow.at_raises(&tasks)) {
            (PendingVerdict::SettledAtEveryExit, RaiseVerdict::OpenAtTheRaiseOf { .. }) => {
                Some(LaunchJoins::AwaitedAtEveryNormalExit)
            }
            (PendingVerdict::SettledAtEveryExit, RaiseVerdict::SettledAtEveryRaise) => None,
            (PendingVerdict::StillPendingAt { .. }, _) => self
                .subject
                .may_be_left_running
                .then_some(LaunchJoins::MayOutliveTheFrame),
        }?;
        Some((self.subject.local, joins))
    }
}

impl Candidate<HeldObject> {
    /// Whether every task on the object has ended wherever a normal exit runs.
    fn is_settled_by(&self, flow: &PendingFlow) -> bool {
        let owed = OpenObligations::of(&self.launches);
        flow.verdict(&owed) == PendingVerdict::SettledAtEveryExit
    }
}

impl LentValues<'_> {
    /// The values to ask the flow about.
    pub(super) fn candidates(&self) -> Candidates {
        let tasks_on = self.tasks_on_each_owner();
        Candidates {
            owners: self.owners(&tasks_on),
            left_to_tasks: self.left_to_tasks(&tasks_on),
            objects: self.objects(),
            reassigned: self.reassigned(),
            handles: self.handles(),
        }
    }

    /// Every local a launch lends a value of, with the launches that do.
    fn tasks_on_each_owner(&self) -> HashMap<LocalId, Vec<&Launch>> {
        let mut tasks_on: HashMap<LocalId, Vec<&Launch>> = HashMap::new();
        for launch in &self.survey.launches {
            for owner in self.survey.owners_lent_by(launch) {
                tasks_on.entry(owner).or_default().push(launch);
            }
        }
        tasks_on
    }

    /// The unnamed owners of `tasks_on` the frame cannot wait for every task of.
    fn left_to_tasks(&self, tasks_on: &HashMap<LocalId, Vec<&Launch>>) -> Vec<LocalId> {
        let unnamed = tasks_on
            .iter()
            .filter(|(owner, _)| self.unnamed_owners.contains(owner));
        unnamed
            .filter(|(_, launches)| !launches.iter().all(|launch| launch.is_joinable()))
            .map(|(owner, _)| *owner)
            .collect()
    }

    /// The owners of `tasks_on` the frame can wait for each task of.
    fn owners(&self, tasks_on: &HashMap<LocalId, Vec<&Launch>>) -> Vec<Candidate<LentOwner>> {
        let joinable = tasks_on
            .iter()
            .filter(|(_, launches)| launches.iter().all(|launch| launch.is_joinable()));
        joinable
            .map(|(local, launches)| Candidate {
                subject: LentOwner {
                    local: *local,
                    may_be_left_running: self.unnamed_owners.contains(local)
                        || launches.iter().any(|l| self.survey.may_expire(l)),
                },
                launches: launches.iter().map(|launch| launch.obligation).collect(),
            })
            .collect()
    }

    /// The locals' allocations that pass every check but the flow one.
    ///
    /// A local is a candidate with all its allocations or not at all: one release
    /// serves whichever arm ran, so an arm left escaping beside a promoted one would
    /// give the binding two owners.
    fn objects(&self) -> Vec<Candidate<HeldObject>> {
        let held = self.survey.allocations.iter();
        held.filter_map(|(local, allocations)| {
            let object = HeldObject {
                local: *local,
                allocations: allocations.clone(),
            };
            match self.only_escapes_by_its_name(&object) {
                true => self.lent(object, TaskHold::Borrows),
                false => None,
            }
        })
        .collect()
    }

    /// The stdlib handles every launch on which is joinable, each with the node that
    /// obtained it: a `new` is an allocation like an object's, and one that escapes
    /// `beyond` its launches is somebody else's to close.
    fn handles(&self) -> Vec<Candidate<HeldObject>> {
        let handles = self.survey.sole_handles();
        handles
            .filter(|(_, obtained)| !self.beyond.contains(obtained))
            .filter_map(|(local, obtained)| {
                let handle = HeldObject {
                    local,
                    allocations: vec![obtained],
                };
                self.lent(handle, TaskHold::LeavesOpen)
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
    fn reassigned(&self) -> Vec<Candidate<HeldObject>> {
        let named = self.survey.launches.iter().flat_map(|l| l.named());
        let launched: HashSet<LocalId> = named.filter(|l| self.rebound.contains(l)).collect();
        launched
            .into_iter()
            .filter_map(|local| {
                let allocations = self.survey.rebound_allocations.get(&local);
                let mut held = HeldObject {
                    local,
                    allocations: allocations.cloned().unwrap_or_default(),
                };
                if !self.only_escapes_by_its_name(&held) {
                    held.allocations.clear();
                }
                self.lent(held, TaskHold::Borrows)
            })
            .collect()
    }

    /// `held` with the tasks on it, when the frame can wait for each and none holds it
    /// harder than `at_most`.
    fn lent(&self, held: HeldObject, at_most: TaskHold) -> Option<Candidate<HeldObject>> {
        let launches = self.survey.joinable_obligations_on(held.local, at_most)?;
        Some(Candidate {
            subject: held,
            launches,
        })
    }

    /// Whether the launches that read the name of `held` are the only way its allocations
    /// escape: none is in `beyond`, and no launch reads one under another name.
    fn only_escapes_by_its_name(&self, held: &HeldObject) -> bool {
        let is_held = |allocation: &HirNodeId| held.allocations.contains(allocation);
        let named = self.survey.launches.iter().flat_map(|l| l.named());
        let launched_by_another_name = named
            .filter(|named| *named != held.local)
            .any(|named| self.origins.origins_of_local(named).iter().any(is_held));
        !launched_by_another_name && !held.allocations.iter().any(|a| self.beyond.contains(a))
    }
}

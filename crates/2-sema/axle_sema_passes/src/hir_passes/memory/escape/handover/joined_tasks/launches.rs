//! The launches of one body, and the heap objects and stdlib handles they are
//! launched on.
//!
//! Entry: a body whose launch handovers are written. Exit: every `spawn`
//! expression described once — what it names, how the frame waits for its task,
//! and whether the task only borrows what it is given — each local bound to a
//! bare escaping allocation paired with that allocation, and each local that is
//! the one name of a stdlib handle.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::{AllocEscape, SpawnRuntime};

use axle_hir::expr::{ArgHandover, HirExpr, HirExprKind, HirLValue, HirSpawn};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_kernel::dataflow::pending::ObligationId;

use crate::hir_passes::memory::escape::handover::last_use::FunctionFacts;

/// What the task does with one value a launch names, from the least it can claim
/// to the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TaskHold {
    /// The argument that carries it is a borrow for the task's run: the frame
    /// still owns and releases it, so releasing after the task ends is the only
    /// release.
    Borrows,
    /// The argument is a stdlib handle nobody is charged with closing: the task
    /// reads the registration and does not release it.
    LeavesOpen,
    /// The argument that carries it is raised, handed over or kept by
    /// the callee, or the result may name it: someone else releases it, or may
    /// still hold it.
    Takes,
}

/// How the frame waits for the task of one launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaunchJoin {
    /// `let f = spawn …`: a later `await f` waits for the task.
    ByItsFuture(LocalId),
    /// `await spawn …`: the task has ended when the expression has a value, so
    /// the launch leaves nothing pending behind it.
    OnTheSpot,
    /// Nothing in the body names the task to wait for it.
    Unnamed,
}

/// One `spawn` expression.
pub(super) struct Launch {
    /// The node of the `spawn` expression.
    pub(super) node: HirNodeId,
    /// The obligation the launch opens, numbered in launch order. A body with
    /// more launches than an id can count gets one the pending engine refuses.
    pub(super) obligation: ObligationId,
    /// How the frame waits for the task. A platform thread is always
    /// [`LaunchJoin::Unnamed`]: no `await` reaches it.
    pub(super) join: LaunchJoin,
    /// Every local read anywhere in the launch arguments, with the most the task
    /// does with its value through any of them.
    holds: HashMap<LocalId, TaskHold>,
}

impl Launch {
    /// The locals the launch arguments read.
    pub(super) fn named(&self) -> impl Iterator<Item = LocalId> + '_ {
        self.holds.keys().copied()
    }

    /// The future a later `await` joins this launch by.
    pub(super) fn awaited_future(&self) -> Option<LocalId> {
        match self.join {
            LaunchJoin::ByItsFuture(future) => Some(future),
            LaunchJoin::OnTheSpot | LaunchJoin::Unnamed => None,
        }
    }
}

/// The launches of a body, in source order, and what a frame may release after
/// them.
pub(super) struct Survey {
    pub(super) launches: Vec<Launch>,
    /// Each local bound by an escaping allocation, with the node of every
    /// allocation it may hold, in declaration order: one for a bare `new`, one
    /// per object arm for a branch.
    pub(super) allocations: Vec<(LocalId, Vec<HirNodeId>)>,
    /// Each rebound local, with every escaping `new` its declaration or one of
    /// its stores gives it.
    pub(super) rebound_allocations: HashMap<LocalId, Vec<HirNodeId>>,
    /// Each never-rebound local a stdlib handle is bound to where it was
    /// obtained, with the node that obtained it.
    handles: Vec<(LocalId, HirNodeId)>,
    /// The locals whose value another name is bound to.
    copied: HashSet<LocalId>,
}

impl Survey {
    /// The obligations of every launch that reads `local`, when there is one and
    /// each is a pooled task the frame can wait for that claims `at_most` this of
    /// the value.
    ///
    /// `None` when no launch reads it, or any does not qualify: a task the frame
    /// cannot name to wait for, or one that keeps what it is given, means the
    /// frame is not the last to read the value.
    pub(super) fn joinable_obligations_on(
        &self,
        local: LocalId,
        at_most: TaskHold,
    ) -> Option<Vec<ObligationId>> {
        let obligations = self
            .launches
            .iter()
            .filter_map(|launch| Some((launch, *launch.holds.get(&local)?)))
            .map(|(launch, hold)| {
                (launch.join != LaunchJoin::Unnamed && hold <= at_most).then_some(launch.obligation)
            })
            .collect::<Option<Vec<_>>>()?;
        (!obligations.is_empty()).then_some(obligations)
    }

    /// The handles only one local names, with the node that obtained each: an
    /// alias launched on would be a task the proof does not see.
    pub(super) fn sole_handles(&self) -> impl Iterator<Item = (LocalId, HirNodeId)> + '_ {
        self.handles
            .iter()
            .copied()
            .filter(|(local, _)| !self.copied.contains(local))
    }

    /// Describe every launch in `body` and pair the locals of
    /// [`FunctionFacts::escaped_allocs`], and the never-rebound locals a branch
    /// of escaping objects initialises, with their allocations.
    pub(super) fn of(body: &HirBlock, cx: &FunctionFacts<'_>, rebound: &HashSet<LocalId>) -> Self {
        let mut walk = SurveyWalk {
            cx,
            rebound,
            joins: HashMap::new(),
            survey: Survey {
                launches: Vec::new(),
                allocations: Vec::new(),
                rebound_allocations: HashMap::new(),
                handles: Vec::new(),
                copied: HashSet::new(),
            },
        };
        walk.visit_block(body);
        walk.survey
    }
}

struct SurveyWalk<'a, 'b> {
    cx: &'a FunctionFacts<'b>,
    rebound: &'a HashSet<LocalId>,
    /// How each `spawn` expression met under its `let` or its `await` is joined,
    /// by node.
    joins: HashMap<HirNodeId, LaunchJoin>,
    survey: Survey,
}

impl SurveyWalk<'_, '_> {
    /// How the frame waits for the task `expr` launches.
    fn join_of(&self, expr: &HirExpr, spawn: &HirSpawn) -> LaunchJoin {
        match spawn.runtime {
            SpawnRuntime::Task | SpawnRuntime::Coroutine => self
                .joins
                .get(&expr.id)
                .copied()
                .unwrap_or(LaunchJoin::Unnamed),
            SpawnRuntime::OsThread | SpawnRuntime::OsThreadCreated => LaunchJoin::Unnamed,
        }
    }

    /// Note how `value` is joined, when it is a launch.
    fn note_join(&mut self, value: &HirExpr, join: LaunchJoin) {
        let launch = value.peel_casts();
        if matches!(launch.kind, HirExprKind::Spawn(_)) {
            self.joins.insert(launch.id, join);
        }
    }

    /// Whether the result of a launch joined by `join` may keep an argument in
    /// use where this walk cannot follow it. A result awaited on the spot is the
    /// call's own value, which the escape walk already follows back to the
    /// arguments it names.
    fn result_hides_an_argument(&self, spawn: &HirSpawn, join: LaunchJoin) -> bool {
        join != LaunchJoin::OnTheSpot
            && self
                .cx
                .tables
                .results
                .result_may_borrow_arguments(&spawn.call)
    }

    /// What `spawn` names, how the frame waits for it, and what its task holds.
    fn describe_launch(&self, expr: &HirExpr, spawn: &HirSpawn) -> Launch {
        let mut holds: HashMap<LocalId, TaskHold> = HashMap::new();
        let join = self.join_of(expr, spawn);
        let result_hides_an_argument = self.result_hides_an_argument(spawn, join);
        for (index, arg) in spawn.launch_args().iter().enumerate() {
            let hold = match result_hides_an_argument {
                true => TaskHold::Takes,
                false => self.hold_on_argument(spawn, index),
            };
            for local in arg.local_reads() {
                let most = holds.entry(local).or_insert(hold);
                *most = hold.max(*most);
            }
        }
        let launched_before = u32::try_from(self.survey.launches.len()).unwrap_or(u32::MAX);
        Launch {
            node: expr.id,
            obligation: ObligationId(launched_before),
            join,
            holds,
        }
    }

    /// The escaping allocations `local` may hold when `init` binds it: a bare
    /// escaping `new`, or a branch whose every arm is `null` or an escaping
    /// heap `new` and one at least is a `new`. A rebound local may hold
    /// something else by the time a task reads it, so it has none.
    fn escaping_allocations_bound(&self, local: LocalId, init: &HirExpr) -> Option<Vec<HirNodeId>> {
        if matches!(init.kind, HirExprKind::HeapAlloc(_)) {
            return self
                .cx
                .escaped_allocs
                .contains(&local)
                .then(|| vec![init.id]);
        }
        let branch = init.peel_casts();
        if !branch.is_branching_value() || self.rebound.contains(&local) {
            return None;
        }
        let mut allocations = Vec::new();
        for arm in branch.value_leaves() {
            let arm = arm.peel_casts();
            match &arm.kind {
                HirExprKind::NullLiteral => {}
                HirExprKind::HeapAlloc(alloc) if alloc.escape == AllocEscape::Escapes => {
                    allocations.push(arm.id);
                }
                _ => return None,
            }
        }
        (!allocations.is_empty()).then_some(allocations)
    }

    /// What the task does with argument `index`. It borrows one whose release the
    /// frame keeps and no callee keeps: the two ways a value outlives the frame's
    /// hold on it through a launch. What the task does with one argument does not
    /// depend on another, so a raised reference beside a lent buffer leaves the
    /// buffer the frame's.
    fn hold_on_argument(&self, spawn: &HirSpawn, index: usize) -> TaskHold {
        let kept = self.cx.tables.callee_keeps(&spawn.call, index);
        match (spawn.arg_handover(index), kept) {
            (ArgHandover::Lent, false) => TaskHold::Borrows,
            (ArgHandover::Abandoned, false) => TaskHold::LeavesOpen,
            (
                ArgHandover::Lent
                | ArgHandover::Abandoned
                | ArgHandover::Transferred(_)
                | ArgHandover::RootTransferred { .. }
                | ArgHandover::CoOwned { .. },
                _,
            ) => TaskHold::Takes,
        }
    }

    /// Note the name `value` reads, when it is one, as copied: into another
    /// binding, a field or an element.
    fn note_copy(&mut self, value: &HirExpr) {
        if let HirExprKind::Local(source) = value.peel_casts().kind {
            self.survey.copied.insert(source);
        }
    }

    /// Note the escaping `new` that `value` gives `local`, when `local` is
    /// rebound: one of the several objects it holds over the body.
    fn note_rebound_allocation(&mut self, local: LocalId, value: &HirExpr) {
        let gives_an_escaping_object = matches!(
            &value.kind,
            HirExprKind::HeapAlloc(alloc) if alloc.escape == AllocEscape::Escapes
        );
        if gives_an_escaping_object && self.rebound.contains(&local) {
            self.survey
                .rebound_allocations
                .entry(local)
                .or_default()
                .push(value.id);
        }
    }

    /// Note `local` when `init` obtains a stdlib handle for it.
    fn note_handle(&mut self, local: LocalId, init: &HirExpr) {
        let obtained = init.peel_casts();
        let obtained_here = matches!(
            obtained.kind,
            HirExprKind::HeapAlloc(_) | HirExprKind::Call(_) | HirExprKind::Await(_)
        );
        let is_handle = self.cx.tables.is_handle(&init.ty);
        if is_handle && obtained_here && !self.rebound.contains(&local) {
            self.survey.handles.push((local, obtained.id));
        }
    }
}

impl HirVisit for SurveyWalk<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = decl.init.as_ref() {
                self.note_join(init, LaunchJoin::ByItsFuture(decl.local));
                self.note_copy(init);
                self.note_handle(decl.local, init);
                self.note_rebound_allocation(decl.local, init);
                if let Some(allocations) = self.escaping_allocations_bound(decl.local, init) {
                    self.survey.allocations.push((decl.local, allocations));
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            self.note_copy(&assign.value);
            if let HirLValue::Local(target) = assign.target {
                self.note_rebound_allocation(target, &assign.value);
            }
        }
        if let HirExprKind::Await(awaited) = &expr.kind {
            self.note_join(&awaited.future, LaunchJoin::OnTheSpot);
        }
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            let launch = self.describe_launch(expr, spawn);
            self.survey.launches.push(launch);
        }
        walk_hir_expr(self, expr);
    }
}

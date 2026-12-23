//! The launches of one body, and the heap objects they are launched on.
//!
//! Entry: a body whose launch handovers are written. Exit: every `spawn`
//! expression described once — what it names, whether it is the whole
//! initialiser of a `let` that holds its future, and whether the task only
//! borrows what it is given — and each local bound to a bare escaping
//! allocation paired with that allocation.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::{AllocEscape, SpawnRuntime};

use axle_hir::expr::{HirExpr, HirExprKind, HirSpawn};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_kernel::dataflow::pending::ObligationId;

use crate::hir_passes::memory::escape::handover::last_use::FunctionFacts;

/// What the task does with one value a launch names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskHold {
    /// The argument that carries it is a borrow for the task's run: the frame
    /// still owns and releases it, so releasing after the task ends is the only
    /// release.
    Borrows,
    /// The argument that carries it is raised, handed over, left open or kept by
    /// the callee, or the result may name it: someone else releases it, or may
    /// still hold it.
    Takes,
}

/// One `spawn` expression.
pub(super) struct Launch {
    /// The node of the `spawn` expression.
    pub(super) node: HirNodeId,
    /// The obligation the launch opens, numbered in launch order. A body with
    /// more launches than an id can count gets one the pending engine refuses.
    pub(super) obligation: ObligationId,
    /// The local that holds its future, when the launch is the whole
    /// initialiser of that `let`.
    pub(super) future: Option<LocalId>,
    pub(super) runtime: SpawnRuntime,
    /// Every local read anywhere in the launch arguments.
    pub(super) named: HashSet<LocalId>,
    /// The `named` locals the task may keep or release itself.
    kept: HashSet<LocalId>,
}

impl Launch {
    /// What the task does with the value of `local`, which the launch names.
    pub(super) fn hold_on(&self, local: LocalId) -> TaskHold {
        match self.kept.contains(&local) {
            true => TaskHold::Takes,
            false => TaskHold::Borrows,
        }
    }

    /// The future an `await` joins this launch by: a pooled task whose future a
    /// `let` holds. `None` for any other launch, which nothing can name to wait
    /// for.
    pub(super) fn joinable_future(&self) -> Option<LocalId> {
        match self.runtime {
            SpawnRuntime::Task | SpawnRuntime::Coroutine => self.future,
            SpawnRuntime::OsThread | SpawnRuntime::OsThreadCreated => None,
        }
    }
}

/// The launches of a body, in source order, and its escaping allocations.
pub(super) struct Survey {
    pub(super) launches: Vec<Launch>,
    /// Each local bound by an escaping allocation, with the node of every
    /// allocation it may hold, in declaration order: one for a bare `new`, one
    /// per object arm for a branch.
    pub(super) allocations: Vec<(LocalId, Vec<HirNodeId>)>,
}

impl Survey {
    /// The obligations of every launch that reads `local`, when there is one and
    /// each is a pooled task a `let` holds that only borrows its arguments.
    ///
    /// `None` when no launch reads it, or any does not qualify: a task the frame
    /// cannot name to wait for, or one that keeps what it is given, means the
    /// frame is not the last to read the value.
    pub(super) fn joinable_obligations_on(&self, local: LocalId) -> Option<Vec<ObligationId>> {
        let touching: Vec<&Launch> = self
            .launches
            .iter()
            .filter(|launch| launch.named.contains(&local))
            .collect();
        let every_launch_is_joinable = touching.iter().all(|launch| {
            launch.joinable_future().is_some() && launch.hold_on(local) == TaskHold::Borrows
        });
        if touching.is_empty() || !every_launch_is_joinable {
            return None;
        }
        Some(touching.iter().map(|launch| launch.obligation).collect())
    }

    /// Describe every launch in `body` and pair the locals of
    /// [`FunctionFacts::escaped_allocs`], and the never-rebound locals a branch
    /// of escaping objects initialises, with their allocations.
    pub(super) fn of(body: &HirBlock, cx: &FunctionFacts<'_>, rebound: &HashSet<LocalId>) -> Self {
        let mut walk = SurveyWalk {
            cx,
            rebound,
            futures: HashMap::new(),
            survey: Survey {
                launches: Vec::new(),
                allocations: Vec::new(),
            },
        };
        walk.visit_block(body);
        walk.survey
    }
}

struct SurveyWalk<'a, 'b> {
    cx: &'a FunctionFacts<'b>,
    rebound: &'a HashSet<LocalId>,
    /// The `spawn` expressions that are a `let`'s whole initialiser, by node,
    /// with the local that takes the future.
    futures: HashMap<HirNodeId, LocalId>,
    survey: Survey,
}

impl SurveyWalk<'_, '_> {
    fn describe(&self, expr: &HirExpr, spawn: &HirSpawn) -> Launch {
        let mut named = HashSet::new();
        let mut kept = HashSet::new();
        let result_may_name_an_argument = self
            .cx
            .tables
            .results
            .result_may_borrow_arguments(&spawn.call);
        for (index, arg) in spawn.launch_args().iter().enumerate() {
            let mut read = NamedLocals::default();
            read.visit_expr(arg);
            if result_may_name_an_argument || !self.is_lent_to_the_task(spawn, index) {
                kept.extend(read.locals.iter().copied());
            }
            named.extend(read.locals);
        }
        let launched_before = u32::try_from(self.survey.launches.len()).unwrap_or(u32::MAX);
        Launch {
            node: expr.id,
            obligation: ObligationId(launched_before),
            future: self.futures.get(&expr.id).copied(),
            runtime: spawn.runtime,
            named,
            kept,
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

    /// The task borrows argument `index` when the frame keeps its release and
    /// no callee keeps it: the two ways a value outlives the frame's hold on it
    /// through a launch. What the task does with one argument does not depend on
    /// another, so a raised reference beside a lent buffer leaves the buffer
    /// the frame's.
    fn is_lent_to_the_task(&self, spawn: &HirSpawn, index: usize) -> bool {
        spawn.arg_handover(index).is_lent() && !self.cx.tables.callee_keeps(&spawn.call, index)
    }
}

impl HirVisit for SurveyWalk<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = decl.init.as_ref() {
                if matches!(init.peel_casts().kind, HirExprKind::Spawn(_)) {
                    self.futures.insert(init.peel_casts().id, decl.local);
                }
                if let Some(allocations) = self.escaping_allocations_bound(decl.local, init) {
                    self.survey.allocations.push((decl.local, allocations));
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            let launch = self.describe(expr, spawn);
            self.survey.launches.push(launch);
        }
        walk_hir_expr(self, expr);
    }
}

/// The locals read anywhere under an expression.
#[derive(Default)]
struct NamedLocals {
    locals: HashSet<LocalId>,
}

impl HirVisit for NamedLocals {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(local) = expr.kind {
            self.locals.insert(local);
        }
        walk_hir_expr(self, expr);
    }
}

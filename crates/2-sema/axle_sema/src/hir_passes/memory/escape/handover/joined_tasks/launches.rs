//! The launches of one body, and the heap objects they are launched on.
//!
//! Entry: a body whose launch handovers are written. Exit: every `spawn`
//! expression described once — what it names, whether it is the whole
//! initialiser of a `let` that holds its future, and whether the task only
//! borrows what it is given — and each local bound to a bare escaping
//! allocation paired with that allocation.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirNodeId, HirSpawn, HirStmt, HirStmtKind, LocalId,
    SpawnRuntime,
};

use super::super::last_use::FunctionFacts;

/// What the task does with the arguments it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskHold {
    /// Every argument is a borrow for the task's run: the frame still owns and
    /// releases each one, so releasing after the task ends is the only
    /// release.
    Borrows,
    /// An argument is raised, handed over, left open or kept by the callee, or
    /// the result may name one: someone else releases it, or may still hold it.
    Takes,
}

/// One `spawn` expression.
pub(super) struct Launch {
    /// The node of the `spawn` expression.
    pub(super) node: HirNodeId,
    /// The local that holds its future, when the launch is the whole
    /// initialiser of that `let`.
    pub(super) future: Option<LocalId>,
    pub(super) runtime: SpawnRuntime,
    /// Every local read anywhere in the launch arguments.
    pub(super) named: HashSet<LocalId>,
    pub(super) hold: TaskHold,
}

impl Launch {
    /// The future an `await` joins this launch by: a pooled task whose future a
    /// `let` holds. `None` for any other launch, which nothing can name to wait
    /// for.
    pub(super) fn joinable_future(&self) -> Option<LocalId> {
        match self.runtime {
            SpawnRuntime::Task => self.future,
            SpawnRuntime::OsThread | SpawnRuntime::OsThreadCreated => None,
        }
    }
}

/// The launches of a body, in source order, and its escaping allocations.
pub(super) struct Survey {
    pub(super) launches: Vec<Launch>,
    /// Each local bound by a bare escaping allocation, with the allocation's
    /// node, in declaration order.
    pub(super) allocations: Vec<(LocalId, HirNodeId)>,
}

impl Survey {
    /// Describe every launch in `body` and pair the locals of
    /// [`FunctionFacts::escaped_allocs`] with their allocations.
    pub(super) fn of(body: &HirBlock, cx: &FunctionFacts<'_>) -> Self {
        let mut walk = SurveyWalk {
            cx,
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
    /// The `spawn` expressions that are a `let`'s whole initialiser, by node,
    /// with the local that takes the future.
    futures: HashMap<HirNodeId, LocalId>,
    survey: Survey,
}

impl SurveyWalk<'_, '_> {
    fn describe(&self, expr: &HirExpr, spawn: &HirSpawn) -> Launch {
        let mut named = NamedLocals::default();
        for arg in spawn.launch_args() {
            named.visit_expr(arg);
        }
        Launch {
            node: expr.id,
            future: self.futures.get(&expr.id).copied(),
            runtime: spawn.runtime,
            named: named.locals,
            hold: self.hold_of(spawn),
        }
    }

    /// The task borrows only when every argument is lent, no callee keeps one,
    /// and the result cannot name one — the three ways a value outlives the
    /// frame's hold on it through a launch.
    fn hold_of(&self, spawn: &HirSpawn) -> TaskHold {
        let tables = self.cx.tables;
        let arguments = spawn.launch_args();
        let every_argument_is_lent = (0..arguments.len()).all(|index| {
            spawn.arg_handover(index).is_lent() && !tables.callee_keeps(&spawn.call, index)
        });
        match every_argument_is_lent && !tables.result_may_borrow_arguments(&spawn.call) {
            true => TaskHold::Borrows,
            false => TaskHold::Takes,
        }
    }
}

impl HirVisit for SurveyWalk<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = decl.init.as_ref() {
                if matches!(init.peel_casts().kind, HirExprKind::Spawn(_)) {
                    self.futures.insert(init.peel_casts().id, decl.local);
                }
                let escaping = self.cx.escaped_allocs.contains(&decl.local);
                if escaping && matches!(init.kind, HirExprKind::HeapAlloc(_)) {
                    self.survey.allocations.push((decl.local, init.id));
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

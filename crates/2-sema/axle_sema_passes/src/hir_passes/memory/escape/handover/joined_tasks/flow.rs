//! The body's control flow as the pending-obligations engine reads it: a
//! launch opens an obligation, an `await` of its future settles it.
//!
//! ```text
//!  let f = spawn read(c);              opens
//!  await f                             settles
//!  await f.timeout(ms)                 settles ── expired ──► a handler finds it open
//!  await (spawn read(c)).timeout(ms)   nothing ── expired ──► a handler finds it open
//!  let r = match … { … => { … } };     what the block leaves running, asked of the block
//!  catch e                             settles the tasks lent only what the `try` declared
//! ```
//!
//! Entry: the body, the launches' obligations and the futures that settle
//! them. Exit: a graph whose nodes carry those effects, or none when the body
//! has control flow the engine would misread.
//!
//! A handler is entered from each point of its `try` that can raise, with what
//! is pending there: a launch that raises was refused and left no task, and a
//! lone `await` that raises has seen its task end.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{HirAwait, HirAwaitTimeout, HirExpr, HirExprKind, OperandRun};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirTryCatchStmt};
use axle_hir::visitor::{walk_hir_expr, walk_hir_pattern, HirVisit};

use axle_sema_facts::cfg::descent::{descend, Descend, HandlerWiring, Part, RaisePoint};
use axle_sema_facts::cfg::unwind::carries_unwind_edge;
use axle_sema_kernel::dataflow::pending::{
    solve_pending, ExitKind, ObligationEffect, ObligationId, OpenObligations, PendingVerdict,
    RaiseMoment,
};

use super::launches::{Launch, LaunchJoin};

/// What one node opens, settles, and how it leaves the body.
pub(super) struct NodeEffect {
    opened: Vec<ObligationId>,
    settled: Vec<ObligationId>,
    exit: ExitKind,
    raise: RaiseMoment,
    /// The tasks only a raise out of the node leaves running.
    left_by_a_raise: Vec<ObligationId>,
}

impl NodeEffect {
    /// The effect of a node that settles `settled` and does nothing else.
    fn settling(settled: Vec<ObligationId>) -> Self {
        Self {
            opened: Vec::new(),
            settled,
            exit: ExitKind::Normal,
            raise: RaiseMoment::Never,
            left_by_a_raise: Vec::new(),
        }
    }
}

impl ObligationEffect for NodeEffect {
    fn opened(&self) -> &[ObligationId] {
        &self.opened
    }

    fn settled(&self) -> &[ObligationId] {
        &self.settled
    }

    fn exit_kind(&self) -> ExitKind {
        self.exit
    }

    fn raise_moment(&self) -> RaiseMoment {
        self.raise
    }

    fn opened_by_a_raise(&self) -> &[ObligationId] {
        &self.left_by_a_raise
    }
}

/// The tables that turn a node's source into its effect.
pub(super) struct JoinEffects<'a> {
    /// Every launch of the body, by its `spawn` expression.
    pub(super) launches: HashMap<HirNodeId, &'a Launch>,
    /// The obligation an `await` of each future settles.
    pub(super) settled_by_awaiting: HashMap<LocalId, ObligationId>,
    /// The locals each task borrows from that the frame may release after it.
    pub(super) lent_by_task: HashMap<ObligationId, Vec<LocalId>>,
    /// The locals that hold several objects over the body.
    pub(super) rebound: &'a HashSet<LocalId>,
    /// What each block read as a value leaves running, by its node, once asked.
    pub(super) left_by_blocks: HashMap<HirNodeId, LeftRunning>,
}

/// The tasks a part of the body leaves running, by the way control leaves it.
#[derive(Clone, Default)]
pub(super) struct LeftRunning {
    /// Once the part has its value.
    after: Vec<ObligationId>,
    /// When it raises instead.
    on_raise: Vec<ObligationId>,
}

impl JoinEffects<'_> {
    fn awaits_in(&self, expr: &HirExpr) -> Vec<ObligationId> {
        let mut awaits = Awaits::default();
        awaits.visit_expr(expr);
        awaits
            .futures
            .iter()
            .filter_map(|future| self.settled_by_awaiting.get(future).copied())
            .collect()
    }

    /// What the expressions of `part` leave running, apart from the launch a `let` names.
    fn left_running_by(&mut self, part: Part<'_>) -> LeftRunning {
        let mut launches = InnerLaunches {
            effects: self,
            left: LeftRunning::default(),
        };
        match part {
            Part::Stmt(stmt) => launches.visit_stmt(stmt),
            Part::Expr(expr) | Part::Tail(expr) => launches.visit_expr(expr),
            Part::Pattern(pattern) => walk_hir_pattern(&mut launches, pattern),
            Part::Synthetic => {}
        }
        launches.left
    }

    /// What a block read as a value leaves running. The graph holds it as one node, so its
    /// own flow is asked. A block the engine refuses leaves everything it launched.
    fn left_running_by_block(&mut self, node: HirNodeId, block: &HirBlock) -> LeftRunning {
        if let Some(known) = self.left_by_blocks.get(&node) {
            return known.clone();
        }
        let launched = self.launched_in(block);
        if launched.is_empty() {
            return LeftRunning::default();
        }
        let flow = descend(block, self).and_then(|cfg| solve_pending(&cfg).ok());
        let is_awaited = |task: &ObligationId| {
            let owed = OpenObligations::of(&[*task]);
            let verdict = flow.as_ref().map(|flow| flow.verdict(&owed));
            verdict == Some(PendingVerdict::SettledAtEveryExit)
        };
        let left = LeftRunning {
            after: launched
                .iter()
                .copied()
                .filter(|task| !is_awaited(task))
                .collect(),
            on_raise: launched,
        };
        self.left_by_blocks.insert(node, left.clone());
        left
    }

    /// The tasks `block` launches at any depth, but those that end before control leaves
    /// their expression.
    fn launched_in(&self, block: &HirBlock) -> Vec<ObligationId> {
        let mut spawns = Spawns::default();
        spawns.visit_block(block);
        let launches = spawns
            .nodes
            .iter()
            .filter_map(|node| self.launches.get(node));
        launches
            .filter(|launch| launch.join != LaunchJoin::OnTheSpot)
            .map(|launch| launch.obligation)
            .collect()
    }

    fn opened_in(&self, stmt: &HirStmt) -> Vec<ObligationId> {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return Vec::new();
        };
        decl.init
            .as_ref()
            .and_then(|init| self.launches.get(&init.peel_casts().id))
            .map(|launch| launch.obligation)
            .into_iter()
            .collect()
    }

    /// The tasks lent nothing but what `protected` declares. A raise that leaves it ends the
    /// scope of each object and releases none, so no later exit owes them a wait.
    ///
    /// A rebound local is left out: a value it displaced is kept beyond its scope.
    fn lent_only_by(&self, protected: &HirBlock) -> Vec<ObligationId> {
        let declared = protected.locals_declared_within();
        let ends_here = |local: &LocalId| declared.contains(local) && !self.rebound.contains(local);
        self.lent_by_task
            .iter()
            .filter(|(_, lent)| lent.iter().all(ends_here))
            .map(|(task, _)| *task)
            .collect()
    }

    /// The tasks `part` awaits on every path through it. A pattern may never be tested, so
    /// it settles nothing.
    fn settled_in(&self, part: Part<'_>) -> Vec<ObligationId> {
        let evaluated = match part {
            Part::Stmt(stmt) => Self::evaluated_by(stmt),
            Part::Expr(expr) | Part::Tail(expr) => Some(expr),
            Part::Pattern(_) | Part::Synthetic => None,
        };
        evaluated
            .map(|expr| self.awaits_in(expr))
            .unwrap_or_default()
    }

    /// The expression a statement evaluates at its own node, when it evaluates
    /// one the way a join can appear in.
    fn evaluated_by(stmt: &HirStmt) -> Option<&HirExpr> {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            return decl.init.as_ref();
        }
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            return Some(expr);
        }
        if let HirStmtKind::Return(value) = &stmt.kind {
            return value.as_ref();
        }
        None
    }
}

impl Descend for JoinEffects<'_> {
    type Node = NodeEffect;
    const HANDLERS: HandlerWiring = HandlerWiring::FromEveryRaise;

    fn raises(&mut self, part: Part<'_>) -> RaisePoint<NodeEffect> {
        let effect = self.node(part);
        match effect.raise {
            RaiseMoment::Never => RaisePoint::Nowhere,
            RaiseMoment::BeforeItsEffect if !effect.left_by_a_raise.is_empty() => {
                RaisePoint::WithEffect(NodeEffect {
                    opened: effect.left_by_a_raise,
                    exit: ExitKind::Unwinding,
                    ..NodeEffect::settling(Vec::new())
                })
            }
            RaiseMoment::BeforeItsEffect => RaisePoint::BeforeItsEffect,
            RaiseMoment::AfterItsEffect => RaisePoint::AfterItsEffect,
        }
    }

    fn enters_handlers_of(&mut self, s: &HirTryCatchStmt) -> Option<NodeEffect> {
        let settled = self.lent_only_by(&s.try_block);
        (!settled.is_empty()).then(|| NodeEffect::settling(settled))
    }

    fn node(&mut self, part: Part<'_>) -> NodeEffect {
        let left = self.left_running_by(part);
        let mut effect = NodeEffect::settling(self.settled_in(part));
        effect.opened = left.after;
        effect.left_by_a_raise = left.on_raise;
        if let Part::Stmt(stmt) = part {
            effect.opened.extend(self.opened_in(stmt));
            if let HirStmtKind::Throw(_) = &stmt.kind {
                effect.exit = ExitKind::Unwinding;
            }
        }
        effect.raise = RaisingSites::of(part).moment_against(&effect);
        effect
    }
}

/// Every `spawn` under a node.
#[derive(Default)]
struct Spawns {
    nodes: Vec<HirNodeId>,
}

impl HirVisit for Spawns {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(_) = &expr.kind {
            self.nodes.push(expr.id);
        }
        walk_hir_expr(self, expr);
    }
}

/// Collects what the expressions of one part leave running.
struct InnerLaunches<'a, 'b> {
    effects: &'a mut JoinEffects<'b>,
    left: LeftRunning,
}

impl HirVisit for InnerLaunches<'_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Block(block) = &expr.kind {
            let left = self.effects.left_running_by_block(expr.id, block);
            self.left.after.extend(left.after);
            self.left.on_raise.extend(left.on_raise);
            return;
        }
        if let HirExprKind::AwaitTimeout(wait) = &expr.kind {
            let bounded = self.effects.launches.get(&wait.future.peel_casts().id);
            self.left
                .on_raise
                .extend(bounded.map(|launch| launch.obligation));
        }
        walk_hir_expr(self, expr);
    }
}

/// The points of one node that can raise.
#[derive(Default)]
struct RaisingSites {
    count: usize,
    /// One of them is a wait that may expire.
    has_a_deadline: bool,
}

impl RaisingSites {
    fn of(part: Part<'_>) -> Self {
        let mut sites = RaisingSites::default();
        match part {
            Part::Stmt(stmt) => {
                // Neither is an expression, and both raise by themselves.
                if let HirStmtKind::Throw(_) | HirStmtKind::SuperCall(_) = &stmt.kind {
                    sites.count += 1;
                }
                sites.visit_stmt(stmt);
            }
            Part::Expr(expr) | Part::Tail(expr) => sites.visit_expr(expr),
            Part::Pattern(pattern) => walk_hir_pattern(&mut sites, pattern),
            Part::Synthetic => {}
        }
        sites
    }

    /// When a node of these sites raises, `effect` being what it opens and settles.
    ///
    /// A task it launches exists once nothing is left to raise. A second raising site may
    /// run ahead of its `await`, and a deadline ends the wait ahead of the task.
    fn moment_against(&self, effect: &NodeEffect) -> RaiseMoment {
        let launches = !effect.opened.is_empty() || !effect.left_by_a_raise.is_empty();
        let awaits = !effect.settled.is_empty();
        let may_raise_unawaited = self.count > 1 || self.has_a_deadline;
        match self.count {
            0 => RaiseMoment::Never,
            _ if launches || (awaits && may_raise_unawaited) => RaiseMoment::BeforeItsEffect,
            _ => RaiseMoment::AfterItsEffect,
        }
    }
}

impl HirVisit for RaisingSites {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.count += usize::from(carries_unwind_edge(expr));
        self.has_a_deadline |= matches!(expr.kind, HirExprKind::AwaitTimeout(_));
        walk_hir_expr(self, expr);
    }
}

/// The futures an `await` consumes, with a deadline or without, on every path through an
/// expression.
///
/// An `await` under a choice, a closure or a block may not run, so the walk stops at
/// each: a join that is not provably executed settles nothing.
#[derive(Default)]
struct Awaits {
    futures: Vec<LocalId>,
}

impl HirVisit for Awaits {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Await(HirAwait { future, .. })
        | HirExprKind::AwaitTimeout(HirAwaitTimeout { future, .. }) = &expr.kind
        {
            self.futures.extend(future.reads_local_under_casts());
        }
        match expr.kind.operand_run() {
            OperandRun::InPlace => walk_hir_expr(self, expr),
            OperandRun::OnSomePaths => {
                if let Some(always_run) = expr.kind.operand_ahead_of_the_choice() {
                    self.visit_expr(always_run);
                }
            }
            OperandRun::InItsBlock | OperandRun::Apart => {}
        }
    }
}

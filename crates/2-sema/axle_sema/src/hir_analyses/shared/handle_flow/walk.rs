//! The double-consumption walk over one function body.
//!
//! Carries a [`Flow`] along the control flow: a branch starts from the state
//! before it and the join keeps what every arm drained; a `return`, `throw`,
//! `break` or `continue` leaves the path, so its state joins the place it
//! jumps to instead of the next statement. A loop body is walked twice, the
//! second time from the state its back edge carries, which is what surfaces
//! a handle drained on one iteration and consumed again on the next.
//!
//! A consumption is reported once per binding and site, however many times
//! the walk passes over the site. The loops, `try` and the short-circuit
//! operators are walked in `control`.

mod control;

use std::collections::HashSet;
use std::mem;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    CaptureSource, HirArraySegment, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind,
    HirLValue, HirStmt, HirStmtKind,
};

use super::flow::{meet, Binding, Flow, Target};
use super::handles::Handles;
use super::summary::ParamSummaries;
use crate::error::SemanticError;

/// Where the paths leaving a loop body early go.
#[derive(Default)]
struct LoopExits {
    breaks: Option<Flow>,
    continues: Option<Flow>,
    /// Every binding read anywhere in the body, nested loops included.
    read: HashSet<Binding>,
}

/// One function's walk. `summaries` says which parameters a callee drains on
/// every normal return; it is empty while the summaries themselves are built.
pub(super) struct DoubleConsume<'a> {
    handles: &'a Handles,
    summaries: &'a ParamSummaries,
    state: Option<Flow>,
    /// Nesting depth of `try` blocks: a callee raising there may be caught
    /// before it drained what it was handed, so its summary is not read.
    try_depth: u32,
    loops: Vec<LoopExits>,
    /// The bindings the loops walked so far read in their bodies, until the
    /// loop that read them ends and settles them.
    loop_read: HashSet<Binding>,
    /// The join of the states at every `return`.
    returns: Option<Flow>,
    /// The join of the states at every `throw` outside a `try`.
    throws: Option<Flow>,
    /// Whether a value is a launch whose handle must be read before the frame
    /// exits; `None` when the walk is not asked.
    marks_launch: Option<&'a dyn Fn(&HirExpr) -> bool>,
    /// Every binding written a new value somewhere in the body.
    rebound: HashSet<Binding>,
    reported: HashSet<(Binding, u32, u32)>,
    errors: Vec<SemanticError>,
}

/// What one walk found.
pub(super) struct Outcome {
    /// The second consumptions, one per binding and site.
    pub(super) errors: Vec<SemanticError>,
    /// The state every normal exit — a `return`, or the end of the body —
    /// joins in; `None` when the body never returns normally.
    pub(super) exits: Option<Flow>,
    /// The state every `throw` outside a `try` leaves in; `None` when there is
    /// none.
    pub(super) throws: Option<Flow>,
    /// The bindings written a new value somewhere: a parameter among them no
    /// longer holds what the caller handed over.
    pub(super) rebound: HashSet<Binding>,
}

impl<'a> DoubleConsume<'a> {
    pub(super) fn new(handles: &'a Handles, summaries: &'a ParamSummaries) -> Self {
        Self {
            handles,
            summaries,
            state: Some(Flow::default()),
            try_depth: 0,
            loops: Vec::new(),
            loop_read: HashSet::new(),
            returns: None,
            throws: None,
            marks_launch: None,
            rebound: HashSet::new(),
            reported: HashSet::new(),
            errors: Vec::new(),
        }
    }

    /// Track, besides double consumption, the handles minted from a launch
    /// `marks_launch` recognises: each is unread, under both polarities, until
    /// the binding is read.
    pub(super) fn tracking_launches(mut self, marks_launch: &'a dyn Fn(&HirExpr) -> bool) -> Self {
        self.marks_launch = Some(marks_launch);
        self
    }

    pub(super) fn run(mut self, body: &HirBlock) -> Outcome {
        self.visit_block(body);
        Outcome {
            exits: meet(self.returns.take(), self.state.take()),
            throws: self.throws.take(),
            errors: self.errors,
            rebound: self.rebound,
        }
    }

    fn drain(&mut self, target: Option<Target>, site: &HirExpr) {
        let Some(target) = target else {
            return;
        };
        let Some(flow) = self.state.as_mut() else {
            return;
        };
        if flow.drain(target) {
            let b = target.binding();
            if self
                .reported
                .insert((b, site.span.start(), site.span.end()))
            {
                self.errors.push(SemanticError::await_consumed_future(
                    self.handles.name(b),
                    site.span,
                ));
            }
        }
    }

    /// `Async::all(fs)` drains every handle it joins: each element of an
    /// array literal, or every element of an array binding.
    fn drain_every(&mut self, futures: &HirExpr, site: &HirExpr) {
        let futures = join_buffer_operand(futures);
        if let HirExprKind::ArrayInit(elements) | HirExprKind::HeapArrayInit { elements, .. } =
            &futures.kind
        {
            for e in elements {
                let target = self.handles.target(e);
                self.drain(target, site);
            }
            return;
        }
        let target = self.handles.target(futures);
        self.drain(target, site);
    }

    /// A call to a function whose summary says it drains a parameter drains
    /// the handle passed there — unless a `try` here may catch the callee's
    /// raise before it drained it.
    fn drain_handed(&mut self, call: &HirCallExpr, site: &HirExpr) {
        if self.try_depth > 0 {
            return;
        }
        let HirCallTarget::Function(fid) = &call.target else {
            return;
        };
        let Some(positions) = self.summaries.get(fid) else {
            return;
        };
        for &position in positions {
            if let Some(arg) = call.args.get(position) {
                let target = self.handles.target(arg);
                self.drain(target, site);
            }
        }
    }

    fn rebind(&mut self, b: Binding, value: Option<&HirExpr>) {
        if !self.handles.tracks(b) {
            return;
        }
        self.rebound.insert(b);
        let copy_of = value.and_then(|v| self.handles.binding(v));
        let minted = copy_of.is_none()
            && value.is_some_and(|v| self.marks_launch.is_some_and(|marks| marks(v)));
        if let Some(flow) = self.state.as_mut() {
            flow.rebind(b, copy_of);
            if minted {
                flow.mint(b);
            } else {
                flow.settle(b);
            }
        }
    }

    fn assign(&mut self, target: &HirLValue, value: &HirExpr) {
        match target {
            HirLValue::Local(id) => self.rebind(Binding::Local(*id), Some(value)),
            HirLValue::Param(id) => self.rebind(Binding::Param(*id), Some(value)),
            HirLValue::Index { receiver, idx, .. } => {
                let Some(b) = self.handles.binding(receiver) else {
                    return;
                };
                let at = if let HirExprKind::IntLiteral(i) = idx.kind {
                    Some(i)
                } else {
                    None
                };
                if let Some(flow) = self.state.as_mut() {
                    flow.refill(b, at);
                }
            }
            HirLValue::Field { .. } | HirLValue::Deref(_) | HirLValue::Error => {}
        }
    }
}

/// The expression whose elements a join drains. `build_join_create`
/// normalises the operand to a fresh heap buffer — a single-spread
/// `ArrayConcat` (`[ ...x ]`) — so `Async::all(x)` and `await all x` reach the
/// walk as that buffer, never as `x`. Peel the spread back to the operand it
/// copies, or the element handles are never marked drained and a second join
/// reads entries the first released.
fn join_buffer_operand(futures: &HirExpr) -> &HirExpr {
    match &futures.kind {
        HirExprKind::ArrayConcat { segments, .. } => match segments.as_slice() {
            [HirArraySegment::Spread(source)] => join_buffer_operand(source),
            _ => futures,
        },
        _ => futures,
    }
}

impl HirVisit for DoubleConsume<'_> {
    /// A closure captures its source by reading it in the creating frame.
    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(id) = source {
            self.read(Binding::Local(*id));
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::If(i) => {
                self.visit_expr(&i.condition);
                let entry = self.state.clone();
                self.visit_block(&i.then_block);
                let then_end = mem::replace(&mut self.state, entry);
                match (i.else_block(), i.else_if()) {
                    (Some(b), _) => self.visit_block(b),
                    (None, Some(ei)) => self.visit_stmt(ei),
                    // No `else`: the fall-through path is the entry state.
                    (None, None) => {}
                }
                self.state = meet(then_end, self.state.take());
            }
            HirStmtKind::While(w) => self.walk_while(w),
            HirStmtKind::DoWhile(dw) => self.walk_do_while(dw),
            HirStmtKind::ForLoop(fl) => self.walk_for(fl),
            HirStmtKind::ForOf(fo) => self.walk_for_of(fo),
            HirStmtKind::TryCatch(tc) => self.walk_try(tc),
            // A declaration binds a fresh handle, so a loop's second pass does
            // not read it as the first pass's.
            HirStmtKind::VariableDecl(v) => {
                walk_hir_stmt(self, stmt);
                self.rebind(Binding::Local(v.local), v.init.as_ref());
            }
            HirStmtKind::Return(_) => {
                walk_hir_stmt(self, stmt);
                self.returns = meet(self.returns.take(), self.state.take());
            }
            HirStmtKind::Throw(_) => {
                walk_hir_stmt(self, stmt);
                let state = self.state.take();
                // A throw inside a `try` may be caught here and the frame go
                // on, so only one outside every `try` is an exit.
                if self.try_depth == 0 {
                    self.throws = meet(self.throws.take(), state);
                }
            }
            HirStmtKind::Break => {
                let state = self.state.take();
                if let Some(exits) = self.loops.last_mut() {
                    exits.breaks = meet(exits.breaks.take(), state);
                }
            }
            HirStmtKind::Continue => {
                let state = self.state.take();
                if let Some(exits) = self.loops.last_mut() {
                    exits.continues = meet(exits.continues.take(), state);
                }
            }
            // Straight-line: no branch, no exit. Enumerated rather than `_`,
            // so a new control-flow form cannot be walked as straight-line.
            HirStmtKind::Expression(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Error => walk_hir_stmt(self, stmt),
            // The source reads nothing here: this release is the compiler's own,
            // emitted for a handle no source use reaches again. Counting its
            // operand as a read would settle exactly the binding E0769 exists to
            // see left unread, so the operand is not walked.
            HirStmtKind::CancelFutureHandle { .. } => {}
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // The operand is evaluated before the verb drains it, so a
            // consumption nested in it — or in a deadline — comes first.
            HirExprKind::Await(a) => {
                walk_hir_expr(self, expr);
                let target = self.handles.target(&a.future);
                self.drain(target, expr);
            }
            HirExprKind::AwaitTimeout(t) => {
                walk_hir_expr(self, expr);
                let target = self.handles.target(&t.future);
                self.drain(target, expr);
            }
            HirExprKind::JoinCreate(j) => {
                walk_hir_expr(self, expr);
                self.drain_every(&j.futures, expr);
            }
            HirExprKind::Call(c) => {
                walk_hir_expr(self, expr);
                self.drain_handed(c, expr);
            }
            HirExprKind::Assign(a) => {
                walk_hir_expr(self, expr);
                self.assign(&a.target, &a.value);
            }
            HirExprKind::Local(id) => self.read(Binding::Local(*id)),
            HirExprKind::Ternary(c) => {
                self.visit_expr(&c.cond);
                let entry = self.state.clone();
                self.visit_expr(&c.then_expr);
                let then_end = mem::replace(&mut self.state, entry);
                self.visit_expr(&c.else_expr);
                self.state = meet(then_end, self.state.take());
                self.visit_expr_post(expr);
            }
            HirExprKind::Match(m) => {
                self.visit_expr(&m.scrutinee);
                let entry = self.state.clone();
                let mut out = None;
                for arm in &m.arms {
                    self.state = entry.clone();
                    self.visit_match_arm(arm);
                    out = meet(out, self.state.take());
                }
                self.state = if m.arms.is_empty() { entry } else { out };
                self.visit_expr_post(expr);
            }
            HirExprKind::LogicBinary(b) => {
                self.walk_short_circuit(&b.lhs, &b.rhs);
                self.visit_expr_post(expr);
            }
            HirExprKind::NullCoalesce(n) => {
                self.walk_short_circuit(&n.lhs, &n.rhs);
                self.visit_expr_post(expr);
            }
            // Neither a consumption nor a branch: plain descent. Enumerated
            // rather than `_`, so a new consuming verb or branch form cannot
            // be walked straight-line and miscount what is drained.
            HirExprKind::Prefetch(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::Compound(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::Error => walk_hir_expr(self, expr),
        }
    }
}

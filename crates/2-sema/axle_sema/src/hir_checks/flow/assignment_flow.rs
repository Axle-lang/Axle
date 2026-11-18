//! The forward "assigned on every path" walk, shared by the checks that ask it.
//!
//! Pipeline role: the one reading of how control flow combines assignments —
//! branches, loops, `try`/`catch`, short-circuit operands, `match` arms —
//! that E0010 (a local read before it is assigned) and E0740 / E0777 (a
//! constructor completing with a field or a `super(...)` unaccounted for) both
//! rest on. Entry: a body and an [`AssignmentFacts`] saying which keys a site
//! defines and what to do at a read or a completion. Exit: the facts have been
//! told about every read and completion with the keys assigned on every path to
//! it; nothing is mutated.
//!
//! # Why one walk
//!
//! The two checks differ in what a "key" is and in what they report, and in
//! nothing else. A walk each meant two answers to "does an assignment inside
//! this expression survive past it": one of them listed the short-circuiting
//! expressions and walked any other straight-line, so an expression added later
//! would count as always executed, the direction that lets a null field through.
//! The expression match here has no wildcard, so a new variant breaks this file
//! instead.
//!
//! # The approximations, and which way they lean
//!
//! A loop body may run zero times, so what it assigns never survives it; a
//! `do`/`while` body runs once, unless it can `break` or `continue` before its
//! tail. A `catch` starts from the state before the `try`, because a raise can
//! precede any assignment inside it: the lattice's handler policy,
//! `HandlerEntry::StartOfTheBlock`, stated beside [`MustAssigned`]. Each errs
//! towards *fewer* keys assigned, so a check refuses some valid programs and
//! never accepts a read or a completion some path reaches unassigned.

use std::hash::Hash;
use std::mem;

use axle_diagnostics::Span;
use axle_hir::visitor::{self, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId};
use axle_sema_kernel::dataflow::handler_entry::ProtectedBlock;
use axle_sema_kernel::dataflow::must_assigned::MustAssigned;

/// A place in the body that may assign a key.
pub(in crate::hir_checks) enum Definition<'a> {
    /// A `let` that carries an initialiser.
    Declaration(LocalId),
    /// A plain `=` to this target.
    Store(&'a HirLValue),
    /// A compound assignment or an increment: it reads the target first, so a
    /// check that tracks reads may still count it as a definition.
    Update(&'a HirLValue),
    /// A `super(...)` call.
    SuperCall,
}

/// What a check brings to the walk: its key, and what it does at the points it
/// cares about.
pub(in crate::hir_checks) trait AssignmentFacts {
    /// What is being tracked.
    type Key: Copy + Eq + Hash;

    /// The key `site` assigns, or `None` when the site assigns nothing this
    /// check tracks.
    fn definition(&self, site: Definition<'_>) -> Option<Self::Key>;

    /// A local is read, with the keys assigned on every path to the read.
    fn read_local(&mut self, _local: LocalId, _span: Span, _assigned: &MustAssigned<Self::Key>) {}

    /// A `return` completes, with the keys assigned on every path to it.
    fn completes(&mut self, _span: Span, _assigned: &MustAssigned<Self::Key>) {}

    /// The keys a `defer` body is checked against, or `None` when the check
    /// leaves `defer` bodies out.
    ///
    /// A deferred body runs at scope exit, after statements that follow it in
    /// the source, so the state at its position says nothing about it.
    fn deferred_baseline(&self) -> Option<MustAssigned<Self::Key>> {
        None
    }
}

/// The walk: the facts, and the keys assigned on every path to the point reached.
pub(in crate::hir_checks) struct AssignmentFlow<F: AssignmentFacts> {
    facts: F,
    assigned: MustAssigned<F::Key>,
}

impl<F: AssignmentFacts> AssignmentFlow<F> {
    /// A walk at the start of a body, with nothing assigned.
    pub(in crate::hir_checks) fn new(facts: F) -> Self {
        Self {
            facts,
            assigned: MustAssigned::nothing_assigned(),
        }
    }

    /// Tell the facts the body completes here by falling off its end.
    pub(in crate::hir_checks) fn complete_at(&mut self, span: Span) {
        self.facts.completes(span, &self.assigned);
    }

    /// Walk a block's statements, then its trailing expression.
    pub(in crate::hir_checks) fn visit_scope(&mut self, block: &HirBlock) {
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        if let Some(result) = &block.result {
            self.visit_expr(result);
        }
    }

    fn define(&mut self, site: Definition<'_>) {
        if let Some(key) = self.facts.definition(site) {
            self.assigned.assign(key);
        }
    }

    /// The post-state of one arm, run over a clone so the sibling starts clean.
    fn run_branch(&mut self, body: impl FnOnce(&mut Self)) -> MustAssigned<F::Key> {
        let saved = self.assigned.clone();
        body(self);
        mem::replace(&mut self.assigned, saved)
    }

    /// Continue from the meet of the arms that reach the join. When none does,
    /// nothing after the join is reachable and the state stays as it was.
    fn join(&mut self, survivors: Vec<MustAssigned<F::Key>>) {
        if let Some(met) = MustAssigned::meet(survivors) {
            self.assigned = met;
        }
    }

    /// The sub-expressions a target evaluates, which run whether or not the
    /// store defines a tracked key.
    fn visit_target_operands(&mut self, target: &HirLValue) {
        match target {
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
            HirLValue::Field { receiver, .. } => self.visit_expr(receiver),
            HirLValue::Index { receiver, idx, .. } => {
                self.visit_expr(receiver);
                self.visit_expr(idx);
            }
            HirLValue::Deref(inner) => self.visit_expr(inner),
        }
    }

    fn visit_if(&mut self, branch: &axle_hir::HirIfStmt) {
        self.visit_expr(&branch.condition);
        let then_state = self.run_branch(|s| s.visit_scope(&branch.then_block));
        let then_leaves = branch.then_block.leaves_join();
        // An `else if` is itself an `if` statement: it recurses through this join.
        let (else_state, else_leaves) = match (branch.else_block(), branch.else_if()) {
            (Some(block), _) => (
                self.run_branch(|s| s.visit_scope(block)),
                block.leaves_join(),
            ),
            (None, Some(chained)) => (
                self.run_branch(|s| s.visit_stmt(chained)),
                chained.leaves_join(),
            ),
            // No `else`: the fall-through arm assigns nothing and never diverges.
            (None, None) => (self.assigned.clone(), false),
        };
        let mut survivors = Vec::new();
        if !then_leaves {
            survivors.push(then_state);
        }
        if !else_leaves {
            survivors.push(else_state);
        }
        self.join(survivors);
    }

    /// Each handler starts where [`MustAssigned`]'s handler policy says, the
    /// state before the `try`.
    fn visit_try(&mut self, attempt: &axle_hir::HirTryCatchStmt) {
        let observed = ProtectedBlock {
            before: self.assigned.clone(),
            raising_sites: None,
            after_every_release: None,
        };
        let handler_entry = observed
            .handler_entry()
            .expect("the assignment flow needs no observation of a protected block");
        let try_state = self.run_branch(|s| s.visit_scope(&attempt.try_block));
        let mut survivors = Vec::new();
        if !attempt.try_block.leaves_join() {
            survivors.push(try_state);
        }
        for clause in &attempt.catches {
            let catch_state = self.run_branch(|s| {
                s.assigned = handler_entry.clone();
                s.visit_scope(&clause.body)
            });
            if !clause.body.leaves_join() {
                survivors.push(catch_state);
            }
        }
        self.join(survivors);
        // `finally` runs on every exit, so it threads over the joined state.
        if let Some(finally_block) = &attempt.finally_block {
            self.visit_scope(finally_block);
        }
    }

    fn visit_defer(&mut self, deferred: &HirStmt) {
        let Some(baseline) = self.facts.deferred_baseline() else {
            return;
        };
        let saved = mem::replace(&mut self.assigned, baseline);
        self.visit_stmt(deferred);
        self.assigned = saved;
    }
}

impl<F: AssignmentFacts> HirVisit for AssignmentFlow<F> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    self.visit_expr(init);
                    self.define(Definition::Declaration(decl.local));
                }
            }
            // A normal completion; the returned expression runs before the exit.
            HirStmtKind::Return(value) => {
                if let Some(value) = value {
                    self.visit_expr(value);
                }
                self.facts.completes(stmt.span, &self.assigned);
            }
            HirStmtKind::If(branch) => self.visit_if(branch),
            HirStmtKind::While(w) => {
                self.visit_expr(&w.condition);
                let _ = self.run_branch(|s| s.visit_scope(&w.body));
            }
            HirStmtKind::DoWhile(dw) => {
                match dw.body.can_break_or_continue() {
                    // A `break` or `continue` on the first pass can skip a tail
                    // assignment, so the body's assignments are not certain.
                    true => {
                        let _ = self.run_branch(|s| s.visit_scope(&dw.body));
                    }
                    false => self.visit_scope(&dw.body),
                }
                self.visit_expr(&dw.condition);
            }
            HirStmtKind::ForLoop(fl) => {
                if let Some(init) = &fl.init {
                    self.visit_stmt(init);
                }
                if let Some(cond) = &fl.condition {
                    self.visit_expr(cond);
                }
                // The update runs after the body and sees what it assigned.
                let _ = self.run_branch(|s| {
                    s.visit_scope(&fl.body);
                    if let Some(update) = &fl.update {
                        s.visit_expr(update);
                    }
                });
            }
            HirStmtKind::ForOf(fo) => {
                self.visit_expr(&fo.iterable);
                let _ = self.run_branch(|s| s.visit_scope(&fo.body));
            }
            HirStmtKind::Defer(deferred) => self.visit_defer(deferred),
            HirStmtKind::TryCatch(attempt) => self.visit_try(attempt),
            HirStmtKind::Synchronized(s) => {
                self.visit_expr(&s.lock);
                self.visit_scope(&s.body);
            }
            HirStmtKind::Block(block) => self.visit_scope(block),
            HirStmtKind::SuperCall(call) => {
                for arg in &call.args {
                    self.visit_expr(arg);
                }
                self.define(Definition::SuperCall);
            }
            // Enumerated, not `_`: a new statement that branches or loops must
            // not be walked straight-line and have its assignments counted as
            // certain.
            HirStmtKind::Expression(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Error => visitor::walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => self.facts.read_local(*id, expr.span, &self.assigned),
            HirExprKind::Assign(a) => {
                // The value runs first: `self.p = self.q = v` defines `q`, then `p`.
                self.visit_expr(&a.value);
                self.define(Definition::Store(&a.target));
                self.visit_target_operands(&a.target);
            }
            HirExprKind::Compound(c) => {
                self.visit_expr(&c.value);
                self.define(Definition::Update(&c.target));
                self.visit_target_operands(&c.target);
            }
            HirExprKind::IncDec(d) => {
                self.define(Definition::Update(&d.target));
                self.visit_target_operands(&d.target);
            }
            // The condition runs; each arm may not.
            HirExprKind::Ternary(t) => {
                self.visit_expr(&t.cond);
                let then_state = self.run_branch(|s| s.visit_expr(&t.then_expr));
                let else_state = self.run_branch(|s| s.visit_expr(&t.else_expr));
                self.join(vec![then_state, else_state]);
            }
            // The right operand is skipped on one path.
            HirExprKind::LogicBinary(b) => {
                self.visit_expr(&b.lhs);
                let _ = self.run_branch(|s| s.visit_expr(&b.rhs));
            }
            HirExprKind::NullCoalesce(n) => {
                self.visit_expr(&n.lhs);
                let _ = self.run_branch(|s| s.visit_expr(&n.rhs));
            }
            // A key survives only if every arm assigns it. Lowering refuses a
            // `match` that does not cover its scrutinee, so a `Match` that
            // reaches this walk is exhaustive and no path skips the arms; a
            // guarded arm that fails falls to a later arm, never past them.
            HirExprKind::Match(m) => {
                self.visit_expr(&m.scrutinee);
                let mut survivors = Vec::new();
                for arm in &m.arms {
                    let arm_state = self.run_branch(|s| {
                        if let Some(guard) = &arm.guard {
                            s.visit_expr(guard);
                        }
                        s.visit_expr(&arm.body);
                    });
                    // An arm that exits leaves the join, as an `if` arm does.
                    if !arm.body.diverges() {
                        survivors.push(arm_state);
                    }
                }
                self.join(survivors);
            }
            HirExprKind::MatchType(m) => {
                let arms = m
                    .arms
                    .iter()
                    .map(|arm| self.run_branch(|s| s.visit_expr(&arm.body)))
                    .collect();
                self.join(arms);
            }
            // A value-position block runs unconditionally, like a nested block.
            HirExprKind::Block(block) | HirExprKind::AsyncBlock(block) => self.visit_scope(block),
            // A closure body runs when called, not when built: its stores and
            // reads belong to the call, not to this point.
            HirExprKind::Closure(_) => {}
            // Enumerated, not `_`: a new expression that evaluates an operand
            // conditionally must not be walked straight-line and have what it
            // assigns counted as certain.
            HirExprKind::IntLiteral(_)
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
            | HirExprKind::Prefetch(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Call(_)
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
            | HirExprKind::Spawn(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::Error => visitor::walk_hir_expr(self, expr),
        }
    }
}

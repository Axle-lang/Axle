//! The per-constructor forward walk: which required fields are proven assigned
//! at each normal exit.

use std::collections::HashSet;
use std::mem;

use axle_hir::visitor::{self, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, TypeId};

use super::fields::RequiredField;
use crate::error::SemanticError;

/// The forward dataflow state at one program point: the required fields proven
/// assigned, and whether a `super(...)` has run.
///
/// One state, not two walks: a `super(...)` sits in the same arms a field store
/// does, so both facts join at the same sites by the same rule.
#[derive(Clone)]
struct State {
    assigned: HashSet<u32>,
    super_called: bool,
}

/// What a constructor owes when it completes, both halves of it.
///
/// The walk establishes both in one pass and neither derives from the other.
pub(super) struct CtorRules<'a> {
    /// The class's own non-nullable heap fields (E0740).
    pub(super) required: &'a [RequiredField],
    /// The base class's name when the inherited half must not stay zero: no
    /// zero-argument base constructor exists, so a completing path that neither
    /// calls `super(...)` nor writes those fields leaves them zero.
    pub(super) super_required: Option<&'a str>,
    /// The inherited fields' layout indices, accepted in place of a `super(...)`.
    pub(super) inherited: &'a [u32],
}

/// Forward field definite-assignment dataflow. `assigned` is the set of
/// required field indices proven assigned on every path to the current point.
pub(super) struct CtorFieldInit<'a> {
    class: TypeId,
    class_name: String,
    rules: CtorRules<'a>,
    state: State,
    reported: HashSet<u32>,
    super_reported: bool,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> CtorFieldInit<'a> {
    /// Start with nothing proven.
    pub(super) fn new(
        class: TypeId,
        class_name: String,
        rules: CtorRules<'a>,
        errors: &'a mut Vec<SemanticError>,
    ) -> Self {
        Self {
            class,
            class_name,
            rules,
            state: State {
                assigned: HashSet::new(),
                super_called: false,
            },
            reported: HashSet::new(),
            super_reported: false,
            errors,
        }
    }

    /// Report every required field not yet assigned at a normal exit, once per
    /// field. `span` points at the exit.
    pub(super) fn report_missing(&mut self, span: axle_diagnostics::Span) {
        for rf in self.rules.required {
            if !self.state.assigned.contains(&rf.index) && self.reported.insert(rf.index) {
                self.errors
                    .push(SemanticError::ctor_field_maybe_uninitialized(
                        &self.class_name,
                        &rf.name,
                        &rf.ty,
                        span,
                    ));
            }
        }
        if let Some(base) = self.rules.super_required {
            let inherited_written = self
                .rules
                .inherited
                .iter()
                .all(|index| self.state.assigned.contains(index));
            if !self.state.super_called && !inherited_written && !self.super_reported {
                self.super_reported = true;
                self.errors.push(SemanticError::ctor_missing_super_call(
                    &self.class_name,
                    base,
                    span,
                ));
            }
        }
    }

    /// Mark the field written by `self.<index> = …`.
    ///
    /// An inherited field counts too: a derived constructor may initialise the
    /// base half itself instead of calling `super(...)`, as a synthesised stdlib
    /// constructor does. The store is on `self` either way.
    fn mark_self_field_write(&mut self, target: &HirLValue) {
        if let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = target
        {
            if !matches!(receiver.kind, HirExprKind::SelfExpr) {
                return;
            }
            if *origin == self.class || self.rules.inherited.contains(index) {
                self.state.assigned.insert(*index);
            }
        }
    }

    /// The arm's post-state, run over a clone so the sibling starts clean.
    fn run_branch(&mut self, body: impl FnOnce(&mut Self)) -> State {
        let saved = self.state.clone();
        body(self);
        mem::replace(&mut self.state, saved)
    }

    /// A fact survives a merge only if every surviving arm established it.
    fn join(&mut self, survivors: Vec<State>) {
        if let Some((first, rest)) = survivors.split_first() {
            let mut merged = first.assigned.clone();
            let mut super_called = first.super_called;
            for s in rest {
                merged.retain(|id| s.assigned.contains(id));
                super_called &= s.super_called;
            }
            self.state = State {
                assigned: merged,
                super_called,
            };
        }
    }

    /// The sub-expressions an assignment target evaluates, which run whether or
    /// not the store writes a tracked field.
    fn visit_lvalue_operands(&mut self, target: &HirLValue) {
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

    pub(super) fn visit_scope(&mut self, block: &HirBlock) {
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        if let Some(result) = &block.result {
            self.visit_expr(result);
        }
    }
}

impl<'a> HirVisit for CtorFieldInit<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            // A normal completion; the returned expression runs before the exit.
            HirStmtKind::Return(e) => {
                if let Some(e) = e {
                    self.visit_expr(e);
                }
                self.report_missing(stmt.span);
            }
            // A `throw` abandons the half-built object; the thrown value is still evaluated.
            HirStmtKind::Throw(t) => self.visit_expr(&t.value),
            HirStmtKind::If(i) => {
                self.visit_expr(&i.condition);
                let then_state = self.run_branch(|s| s.visit_scope(&i.then_block));
                let then_div = i.then_block.leaves_join();
                let (else_state, else_div) = match (i.else_block(), i.else_if()) {
                    (Some(b), _) => (self.run_branch(|s| s.visit_scope(b)), b.leaves_join()),
                    (None, Some(ei)) => (self.run_branch(|s| s.visit_stmt(ei)), ei.leaves_join()),
                    // No else: the fall-through arm assigns nothing.
                    (None, None) => (self.state.clone(), false),
                };
                let mut survivors = Vec::new();
                if !then_div {
                    survivors.push(then_state);
                }
                if !else_div {
                    survivors.push(else_state);
                }
                self.join(survivors);
            }
            // A loop body may run zero times, so its assignments never survive
            // to the post-loop state (a `do-while` runs once — thread it).
            HirStmtKind::While(w) => {
                self.visit_expr(&w.condition);
                let _ = self.run_branch(|s| s.visit_scope(&w.body));
            }
            HirStmtKind::DoWhile(dw) => {
                // A first-iteration `break`/`continue` can skip a tail assignment, so
                // the assignments are then discarded (E0740 may fire on valid code,
                // never miss a null field).
                if dw.body.can_break_or_continue() {
                    let _ = self.run_branch(|s| s.visit_scope(&dw.body));
                } else {
                    self.visit_scope(&dw.body);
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
            // A throw can occur anywhere in the try body: keep fields assigned on
            // every falling-through path (try ∩ each catch), from the pre-try state.
            HirStmtKind::TryCatch(tc) => {
                let try_state = self.run_branch(|s| s.visit_scope(&tc.try_block));
                let mut survivors = Vec::new();
                if !tc.try_block.leaves_join() {
                    survivors.push(try_state);
                }
                for clause in &tc.catches {
                    let catch_state = self.run_branch(|s| s.visit_scope(&clause.body));
                    if !clause.body.leaves_join() {
                        survivors.push(catch_state);
                    }
                }
                self.join(survivors);
                if let Some(finally_block) = &tc.finally_block {
                    self.visit_scope(finally_block);
                }
            }
            // Runs its body unconditionally, like a nested block.
            HirStmtKind::Synchronized(s) => self.visit_scope(&s.body),
            // An initialiser runs unconditionally: `let t = self.p = alloc()` assigns `p`.
            HirStmtKind::VariableDecl(v) => {
                if let Some(init) = &v.init {
                    self.visit_expr(init);
                }
            }
            HirStmtKind::Expression(e) => self.visit_expr(e),
            // A nested block is entered directly.
            HirStmtKind::Block(b) => self.visit_scope(b),
            // Joins like any fact: a `super` under one branch leaves the base zero on the other.
            HirStmtKind::SuperCall(sc) => {
                self.state.super_called = true;
                for arg in &sc.args {
                    self.visit_expr(arg);
                }
            }
            // These assign no required field and open no join; enumerated so a new
            // `HirStmtKind` that could assign one breaks this match.
            HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Free(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
    }

    /// Descend: a `self.f = …` also appears as a call argument, in a chained
    /// store and as a returned or thrown value; skipping it gives a false E0740.
    ///
    /// Intra-expression control flow joins like the statement `if`: a field
    /// written in one ternary or match arm is *not* assigned afterwards. The
    /// generic walk would turn that false positive into a false negative, the
    /// direction that segfaults.
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => {
                // The value runs first: `self.p = self.q = v` marks `q` then `p`.
                self.visit_expr(&a.value);
                self.mark_self_field_write(&a.target);
                self.visit_lvalue_operands(&a.target);
            }
            // The condition runs; each arm may not.
            HirExprKind::Ternary(t) => {
                self.visit_expr(&t.cond);
                let then_state = self.run_branch(|s| s.visit_expr(&t.then_expr));
                let else_state = self.run_branch(|s| s.visit_expr(&t.else_expr));
                self.join(vec![then_state, else_state]);
            }
            // The right operand is short-circuited away on one path.
            HirExprKind::LogicBinary(b) => {
                self.visit_expr(&b.lhs);
                let _ = self.run_branch(|s| s.visit_expr(&b.rhs));
            }
            HirExprKind::NullCoalesce(n) => {
                self.visit_expr(&n.lhs);
                let _ = self.run_branch(|s| s.visit_expr(&n.rhs));
            }
            // Exactly one arm runs: a field survives only if every arm writes it.
            HirExprKind::Match(m) => {
                self.visit_expr(&m.scrutinee);
                let arms = m
                    .arms
                    .iter()
                    .map(|arm| {
                        self.run_branch(|s| {
                            if let Some(g) = &arm.guard {
                                s.visit_expr(g);
                            }
                            s.visit_expr(&arm.body);
                        })
                    })
                    .collect();
                self.join(arms);
            }
            // `match type` folds at instantiation; until then no arm's writes survive.
            HirExprKind::MatchType(m) => {
                let arms = m
                    .arms
                    .iter()
                    .map(|arm| self.run_branch(|s| s.visit_expr(&arm.body)))
                    .collect();
                self.join(arms);
            }
            // A value-position block runs unconditionally — thread it.
            HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => self.visit_scope(b),
            // A closure body runs when called, not built: its writes never count.
            HirExprKind::Closure(_) => {}
            _ => visitor::walk_hir_expr(self, expr),
        }
    }
}

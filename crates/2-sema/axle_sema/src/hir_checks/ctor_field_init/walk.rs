//! The per-constructor forward walk: which required fields are proven assigned
//! at each normal exit.

use std::collections::HashSet;
use std::mem;

use axle_hir::control_flow::{arm_leaves_join, body_can_break_or_continue, stmt_leaves_join};
use axle_hir::visitor::{self, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, TypeId};

use super::fields::RequiredField;
use crate::error::SemanticError;

/// The forward dataflow state at one program point: the required fields proven
/// assigned, and whether a `super(...)` has run.
///
/// One state and not two walks: a `super(...)` sits inside the same `if` /
/// loop / `try` arms a field store does, so the two facts have to be joined at
/// the same sites by the same rule.
#[derive(Clone)]
struct State {
    assigned: HashSet<u32>,
    super_called: bool,
}

/// What a constructor owes when it completes, both halves of it.
///
/// They travel together — the walk establishes both in one pass, over the same
/// arms — and neither is derivable from the other, so they are read once per
/// constructor and carried as one value.
pub(super) struct CtorRules<'a> {
    /// The class's own non-nullable heap fields (E0740).
    pub(super) required: &'a [RequiredField],
    /// The base class's name when the inherited half must not be left at zero —
    /// the base chain declares no zero-argument constructor, so a completing
    /// path that neither calls `super(...)` nor writes the inherited fields
    /// itself leaves them at zero.
    pub(super) super_required: Option<&'a str>,
    /// The inherited fields' layout indices: the half of the evidence
    /// `super_required` accepts in place of a `super(...)`, since a constructor
    /// may initialise them itself.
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
    /// Start the walk with nothing proven: `assigned` is the set that grows as
    /// stores are seen, so an empty one is the honest state at a body's entry.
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

    /// Report every required field not yet assigned at a normal exit
    /// (`return` / fall-through). `span` points at the exit. Reported once per
    /// field so one constructor doesn't rain a diagnostic per exit.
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
    /// A required field is one of this class's own; an inherited one counts
    /// too — a derived constructor may initialise the base half itself
    /// instead of calling `super(...)`, which is exactly what the synthesised
    /// constructor of a stdlib class does. The origin is not consulted for the
    /// inherited half: the store is written on `self` either way.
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

    /// Run `body` over a clone of the state, returning the arm's post-state
    /// and leaving `self.state` untouched for the sibling arm.
    fn run_branch(&mut self, body: impl FnOnce(&mut Self)) -> State {
        let saved = self.state.clone();
        body(self);
        mem::replace(&mut self.state, saved)
    }

    /// A fact survives a merge only when every surviving arm established it:
    /// fields intersect, `super_called` is the conjunction. A diverging arm
    /// contributes nothing.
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

    /// Visit the sub-expressions an assignment target evaluates — a field
    /// receiver, an index subscript, a deref operand — which run whether or
    /// not the store itself writes a tracked field.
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
            // A `return` is a normal completion: every required field must be
            // assigned here. The returned expression runs *before* the exit,
            // so `return (self.p = x);` assigns `p` and must not be reported.
            HirStmtKind::Return(e) => {
                if let Some(e) = e {
                    self.visit_expr(e);
                }
                self.report_missing(stmt.span);
            }
            // A `throw` abandons the half-built object — no teardown, no
            // requirement. It diverges, so nothing after it on this path runs;
            // the thrown value is still evaluated, so a field written while
            // building it counts on the paths that reach here.
            HirStmtKind::Throw(t) => self.visit_expr(&t.value),
            HirStmtKind::If(i) => {
                self.visit_expr(&i.condition);
                let then_state = self.run_branch(|s| s.visit_scope(&i.then_block));
                let then_div = arm_leaves_join(&i.then_block);
                let (else_state, else_div) = match (i.else_block(), i.else_if()) {
                    (Some(b), _) => (self.run_branch(|s| s.visit_scope(b)), arm_leaves_join(b)),
                    (None, Some(ei)) => {
                        (self.run_branch(|s| s.visit_stmt(ei)), stmt_leaves_join(ei))
                    }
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
                // A do-while body runs once, but a `break`/`continue` on that
                // first iteration can skip a tail assignment, so when either can
                // fire the assignments are discarded (conservative: E0740 may fire
                // on valid code, but never misses a null field that would segfault
                // on teardown). A jump-free body threads straight through.
                if body_can_break_or_continue(&dw.body) {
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
            // A throw can occur at any point in the try body, so a try-only
            // assignment is not guaranteed on the catch path: keep only fields
            // assigned on every falling-through path (try ∩ each catch), from
            // the pre-try state. `finally` runs on every exit, threaded over.
            HirStmtKind::TryCatch(tc) => {
                let try_state = self.run_branch(|s| s.visit_scope(&tc.try_block));
                let mut survivors = Vec::new();
                if !arm_leaves_join(&tc.try_block) {
                    survivors.push(try_state);
                }
                for clause in &tc.catches {
                    let catch_state = self.run_branch(|s| s.visit_scope(&clause.body));
                    if !arm_leaves_join(&clause.body) {
                        survivors.push(catch_state);
                    }
                }
                self.join(survivors);
                if let Some(finally_block) = &tc.finally_block {
                    self.visit_scope(finally_block);
                }
            }
            // `synchronized (lock) { body }` runs its body unconditionally (no
            // zero-run arm), so thread its state straight through like a nested
            // block; divergence is already modelled by `stmt_terminates`.
            HirStmtKind::Synchronized(s) => self.visit_scope(&s.body),
            // A `let x = init;` initialiser runs unconditionally; a field
            // assigned in a chained initialiser (`let t = self.p = alloc()`)
            // is therefore guaranteed here.
            HirStmtKind::VariableDecl(v) => {
                if let Some(init) = &v.init {
                    self.visit_expr(init);
                }
            }
            HirStmtKind::Expression(e) => self.visit_expr(e),
            // A nested block is entered directly.
            HirStmtKind::Block(b) => self.visit_scope(b),
            // `super(...)` runs the base constructor, which is what initialises
            // the inherited half of the object. It joins like any other fact:
            // a `super` under a branch that the other arm does not reach leaves
            // the base at zero on that path.
            HirStmtKind::SuperCall(sc) => {
                self.state.super_called = true;
                for arg in &sc.args {
                    self.visit_expr(arg);
                }
            }
            // The remaining variants never assign a required field and open no
            // branch join: `break`/`continue` (handled by the loop arms),
            // `defer`, and the compiler-inserted teardown / array-idiom
            // statements plus `Error`. Enumerated (no `_`) so a new
            // `HirStmtKind` that could assign a field breaks this match.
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

    /// Descend. A `self.f = …` is not only a statement: it appears as a
    /// call argument (`helper(self.p = alloc())`), inside a chained store
    /// (`self.p = self.q = alloc()`), and as a returned / thrown value.
    /// Without the descent those constructors are correct and reported
    /// anyway — a false E0740 on working code.
    ///
    /// Intra-expression control flow is a join exactly like the statement
    /// `if`: a field written in one ternary / match arm is *not* assigned
    /// afterwards. Handling those here rather than letting the generic walk
    /// mark them keeps the descent from turning a false positive into a
    /// false negative, which is the direction that segfaults.
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => {
                // The value runs before the store, so a chained
                // `self.p = self.q = v` marks `q` then `p`.
                self.visit_expr(&a.value);
                self.mark_self_field_write(&a.target);
                self.visit_lvalue_operands(&a.target);
            }
            // `cond ? a : b` — the condition runs, each arm may not.
            HirExprKind::Ternary(t) => {
                self.visit_expr(&t.cond);
                let then_state = self.run_branch(|s| s.visit_expr(&t.then_expr));
                let else_state = self.run_branch(|s| s.visit_expr(&t.else_expr));
                self.join(vec![then_state, else_state]);
            }
            // `a && b` / `a || b` / `a ?? b` — the left operand runs, the
            // right one is short-circuited away on one path.
            HirExprKind::LogicBinary(b) => {
                self.visit_expr(&b.lhs);
                let _ = self.run_branch(|s| s.visit_expr(&b.rhs));
            }
            HirExprKind::NullCoalesce(n) => {
                self.visit_expr(&n.lhs);
                let _ = self.run_branch(|s| s.visit_expr(&n.rhs));
            }
            // A value-position `match`: the scrutinee runs, then exactly
            // one arm — so a field survives only if every arm writes it.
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
            // `match type` folds to one arm at instantiation; until then no
            // arm is known to run, so none of their writes survive.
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
            // A closure body runs when (and if) the closure is called, not
            // at the point it is built, so its writes never count here.
            HirExprKind::Closure(_) => {}
            _ => visitor::walk_hir_expr(self, expr),
        }
    }
}

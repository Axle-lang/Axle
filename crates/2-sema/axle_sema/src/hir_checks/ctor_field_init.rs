//! **E0740** — a constructor that may complete with a non-nullable heap
//! field left unassigned.
//!
//! A bare `Shared<T>` / `Weak<T>` / owned-object / array / string field
//! satisfies [`zero_init_owner::zero_init_is_a_dangling_owner`]: its zero
//! value is read back as a live pointer — the synthesised destructor
//! releases it (`RefcountDec` / `DropArray` / `StringFree`, each reading
//! through the base pointer) and every access dereferences it.
//! When a constructor leaves such a field unwritten on a path that *completes*
//! construction, `ctor_init` reports `ctor_inits_all = false` and the object
//! is zero-initialised — the field becomes a null pointer that violates its
//! non-null type, and its teardown dereferences the null header (a SEGFAULT).
//!
//! This rule proves, per constructor, that every such field is *definitely
//! assigned* on every path that reaches a normal exit. It is the field
//! counterpart of the E0010 local definite-assignment rule and shares its
//! conservatism contract: a forward dataflow carrying "fields assigned so far",
//! intersected at each branch join, with an arm that `return`s / `throw`s (or
//! terminally `break`s / `continue`s) dropped from the join.
//!
//! A `throw` completes construction abnormally: the half-built object is
//! abandoned (never torn down), so a field unassigned only on a throwing path
//! is fine — the throw arm simply leaves the join. A bare `return` in a
//! constructor is a *normal* exit, so every field must already be assigned
//! there; the rule checks each one.
//!
//! Classes with a base (`extends`) are skipped, mirroring `ctor_init`: proving
//! coverage across the base constructor needs inter-constructor analysis this
//! pass does not model, so it stays conservative and reports nothing there.

use std::collections::HashSet;

use axle_hir::control_flow::{arm_leaves_join, body_can_break_or_continue, stmt_leaves_join};
use axle_hir::visitor::HirVisit;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunctionKind, HirLValue, HirProgram, HirStmt, HirStmtKind,
    HirTypeDef, TypeId,
};

use super::zero_init_owner::zero_init_is_a_dangling_owner;
use crate::error::SemanticError;

/// One field the constructor must assign: its layout index, name, and a
/// rendered type (for the diagnostic).
struct RequiredField {
    index: u32,
    name: String,
    ty: String,
}

/// Run the rule over every constructor in `program`.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        let HirFunctionKind::Constructor { class, .. } = f.kind else {
            continue;
        };
        // A native constructor is the FFI-facing declaration of a body that
        // lives in another module: its empty body is not a path that completes
        // construction, so walking it would report every required field as
        // unassigned. The definition carrying the real stores is a separate
        // `HirFunction` this loop also visits.
        if f.is_native {
            continue;
        }
        let required = required_fields(program, class);
        if required.is_empty() {
            continue;
        }
        let mut checker = CtorFieldInit {
            class,
            class_name: class_name(program, class),
            required: &required,
            assigned: HashSet::new(),
            reported: HashSet::new(),
            errors,
        };
        checker.visit_scope(&f.body);
        // The fall-through exit is a normal completion too — unless the whole
        // body diverges (every path returns / throws before the end), in which
        // case there is no fall-through to check.
        if !arm_leaves_join(&f.body) {
            checker.report_missing(f.body.span);
        }
    }
}

/// The non-nullable heap fields of `class` — the ones whose null value is a
/// type violation that segfaults on teardown. A class with a base is skipped
/// (see the module doc).
fn required_fields(program: &HirProgram, class: TypeId) -> Vec<RequiredField> {
    let Some((_, def)) = program.types.get(class.0 as usize) else {
        return Vec::new();
    };
    let (fields, base) = match def {
        HirTypeDef::Class { fields, base, .. } | HirTypeDef::Exception { fields, base, .. } => {
            (fields, base.is_some())
        }
        HirTypeDef::Struct { fields, .. } => (fields, false),
        _ => return Vec::new(),
    };
    if base {
        return Vec::new();
    }
    fields
        .iter()
        .enumerate()
        .filter(|(_, f)| zero_init_is_a_dangling_owner(&f.ty))
        .map(|(i, f)| RequiredField {
            index: i as u32,
            name: f.name.clone(),
            ty: crate::pretty::pretty_type(&program.types, &f.ty),
        })
        .collect()
}

fn class_name(program: &HirProgram, class: TypeId) -> String {
    match program.types.get(class.0 as usize).map(|(_, def)| def) {
        Some(
            HirTypeDef::Class { name, .. }
            | HirTypeDef::Exception { name, .. }
            | HirTypeDef::Struct { name, .. },
        ) => name.clone(),
        _ => String::new(),
    }
}

/// Forward field definite-assignment dataflow. `assigned` is the set of
/// required field indices proven assigned on every path to the current point.
struct CtorFieldInit<'a> {
    class: TypeId,
    class_name: String,
    required: &'a [RequiredField],
    assigned: HashSet<u32>,
    reported: HashSet<u32>,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> CtorFieldInit<'a> {
    /// Report every required field not yet assigned at a normal exit
    /// (`return` / fall-through). `span` points at the exit. Reported once per
    /// field so one constructor doesn't rain a diagnostic per exit.
    fn report_missing(&mut self, span: axle_diagnostics::Span) {
        for rf in self.required {
            if !self.assigned.contains(&rf.index) && self.reported.insert(rf.index) {
                self.errors
                    .push(SemanticError::ctor_field_maybe_uninitialized(
                        &self.class_name,
                        &rf.name,
                        &rf.ty,
                        span,
                    ));
            }
        }
    }

    /// Mark the field written by `self.<index> = …` on this class.
    fn mark_self_field_write(&mut self, target: &HirLValue) {
        if let HirLValue::Field {
            receiver,
            index,
            origin,
        } = target
        {
            if *origin == self.class && matches!(receiver.kind, HirExprKind::SelfExpr) {
                self.assigned.insert(*index);
            }
        }
    }

    /// Run `body` over a clone of `assigned`, returning the arm's post-state
    /// and leaving `self.assigned` untouched for the sibling arm.
    fn run_branch(&mut self, body: impl FnOnce(&mut Self)) -> HashSet<u32> {
        let saved = self.assigned.clone();
        body(self);
        std::mem::replace(&mut self.assigned, saved)
    }

    /// A field is assigned after a merge only when every surviving arm
    /// assigned it (intersection); a diverging arm contributes nothing.
    fn join(&mut self, survivors: Vec<HashSet<u32>>) {
        if let Some((first, rest)) = survivors.split_first() {
            let mut merged = first.clone();
            for s in rest {
                merged.retain(|id| s.contains(id));
            }
            self.assigned = merged;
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

    fn visit_scope(&mut self, block: &HirBlock) {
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
                    (None, None) => (self.assigned.clone(), false),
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
                // A do-while body runs once, so its assignments normally survive
                // — but a `break`/`continue` on that first iteration can skip a
                // tail field assignment. When either can fire, the assignments
                // are NOT guaranteed: discard them (conservative — E0740 may
                // fire on otherwise-valid code, but never misses a null field
                // that would segfault on teardown). A jump-free body threads
                // straight through as before.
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
            // `synchronized (lock) { body }` runs its body unconditionally
            // (no zero-run arm), so a field assigned inside it is guaranteed
            // on normal exit — thread the body state straight through, like a
            // nested block. Divergence through it is already modelled by
            // `stmt_terminates`, so the fall-through report stays correct.
            HirStmtKind::Synchronized(s) => self.visit_scope(&s.body),
            // `try(resources) { body }` has no catch clause: the body either
            // completes — its assignments then hold at the normal exit — or
            // throws and abandons the half-built object (no join reached). The
            // resource initialisers and the body run unconditionally, so
            // thread both straight through, same as a plain block.
            HirStmtKind::TryResources(tr) => {
                for r in &tr.resources {
                    self.visit_expr(&r.init);
                }
                self.visit_scope(&tr.body);
            }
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
            // The remaining variants never assign a required field and open no
            // branch join, so they leave `assigned` unchanged: `break` /
            // `continue` (loop-local jumps handled by the loop arms), `defer` /
            // `super(...)` (a base ctor is skipped upstream, `required_fields`
            // returns empty for a subclass), and the compiler-inserted teardown
            // / array-idiom statements plus `Error` (none present on the clean
            // HIR this pass runs over). Enumerated (no `_`) so a NEW
            // `HirStmtKind` that could carry a field assignment breaks this
            // match until it is classified — the definite-assignment `_ =>`
            // trap the wildcard watchdog guards against.
            HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Free(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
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
            _ => axle_hir::visitor::walk_hir_expr(self, expr),
        }
    }
}

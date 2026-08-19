//! **E0010** read of a possibly-uninitialized local.
//!
//! Closes the gap the module doc of [`super`] advertises ("init
//! before use") and that no other rule covered: a local declared
//! without an initialiser (`let x : T;`) that is *read* before it is
//! assigned a value on every path reaching the read. Such a program
//! parses and lowers cleanly, then reaches codegen — where a `Direct`
//! local with no initialiser trips an `internal_err` (an ICE, not a
//! user diagnostic). This pass makes the illegal program a clean
//! `compile_fail` and turns the codegen "must have an initialiser"
//! message into a genuinely-unreachable invariant (`sema decides,
//! codegen reads`, CONV-001).
//!
//! ## Conservatism contract (iso-semantic)
//!
//! The rule fires only on a read that is uninitialised on **every**
//! path — never on a read that *some* path initialised. The forward
//! dataflow carries the set of locals "definitely assigned so far";
//! at a branch join it keeps the **intersection** of the surviving
//! arms (an arm that leaves the join — via `return` / `throw`, or a
//! terminal `break` / `continue` to an enclosing loop — does not
//! constrain it). A loop body that may run zero times
//! (`while` / `for` / `for-of`) contributes no post-loop assignment;
//! a `do-while` body runs at least once, so its assignments survive.
//!
//! Only locals declared *without* an initialiser **and** of an
//! SSA-fitting scalar / pointer type are tracked — these are exactly
//! the bindings sema's `slot_class` pass can downgrade to `Direct`,
//! the one shape codegen requires an initialiser for. An aggregate
//! (`Array<T, N>`, struct embedded by value) declared without an
//! initialiser is a materialised buffer on the alloca path, never an
//! ICE, so it is left untracked. Any local whose address is taken
//! (`&x`) anywhere in the body is likewise dropped: codegen
//! materialises a real slot for it, and a flow-only read could
//! misjudge an assignment that happened through the escaped pointer.
//! Each tracked local is reported at most once to avoid cascades.

mod collect;

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind};
use std::collections::{HashMap, HashSet};

use axle_hir::control_flow::{arm_leaves_join, body_can_break_or_continue, stmt_leaves_join};
use axle_hir::LocalId;

/// Run the definite-assignment rule over one function body.
pub(super) fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let tracked = collect::collect_tracked(f);
    if tracked.is_empty() {
        return;
    }
    let names: HashMap<LocalId, String> = f.locals.iter().map(|l| (l.id, l.name.clone())).collect();
    let mut checker = DefiniteAssignment {
        tracked,
        assigned: HashSet::new(),
        assigned_anywhere: collect::collect_assigned_anywhere(f),
        reported: HashSet::new(),
        names,
        errors,
    };
    checker.visit_block(&f.body);
}

/// Forward definite-assignment dataflow. `assigned` is the set of
/// tracked locals proven assigned on every path up to the current
/// program point.
struct DefiniteAssignment<'a> {
    tracked: HashSet<LocalId>,
    assigned: HashSet<LocalId>,
    /// Every local assigned somewhere in the function — the baseline a
    /// deferred body is checked against (see [`collect::collect_assigned_anywhere`]).
    assigned_anywhere: HashSet<LocalId>,
    reported: HashSet<LocalId>,
    names: HashMap<LocalId, String>,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> DefiniteAssignment<'a> {
    /// Flag a read of `id` when it is tracked and not yet proven
    /// assigned. Reported once per local to keep one declaration from
    /// raining diagnostics on every later read.
    fn read_local(&mut self, id: LocalId, span: axle_diagnostics::Span) {
        if self.tracked.contains(&id) && !self.assigned.contains(&id) && self.reported.insert(id) {
            let name = self.names.get(&id).cloned().unwrap_or_default();
            self.errors
                .push(SemanticError::use_of_uninitialized_local(&name, span));
        }
    }

    /// Mark `id` assigned from this point on. A no-op for untracked
    /// locals.
    fn mark_assigned(&mut self, id: LocalId) {
        if self.tracked.contains(&id) {
            self.assigned.insert(id);
        }
    }

    /// Run `body` over a clone of the current `assigned` set and
    /// return the resulting set — the post-state of one branch arm,
    /// leaving `self.assigned` untouched for the sibling arm.
    fn run_branch(&mut self, body: impl FnOnce(&mut Self)) -> HashSet<LocalId> {
        let saved = self.assigned.clone();
        body(self);
        std::mem::replace(&mut self.assigned, saved)
    }

    /// Visit a statement-position block (a fresh lexical scope), then
    /// the trailing result expression if any.
    fn visit_scope(&mut self, block: &HirBlock) {
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        if let Some(result) = &block.result {
            self.visit_expr(result);
        }
    }

    /// Join two surviving branch post-states into `self.assigned`: a
    /// local is assigned after the merge only when both arms assigned
    /// it. An arm that exits the scope (`return` / `throw` on every
    /// path) is dropped from the join by passing only the survivors.
    fn join(&mut self, survivors: Vec<HashSet<LocalId>>) {
        match survivors.split_first() {
            None => {} // every arm diverged — unreachable past here.
            Some((first, rest)) => {
                let mut merged = first.clone();
                for s in rest {
                    merged.retain(|id| s.contains(id));
                }
                self.assigned = merged;
            }
        }
    }
}

impl<'a> HirVisit for DefiniteAssignment<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(v) => {
                if let Some(init) = &v.init {
                    self.visit_expr(init);
                    self.mark_assigned(v.local);
                }
                // No initialiser: the local stays unassigned; the
                // pre-pass already placed it in `tracked`.
            }
            HirStmtKind::If(i) => {
                self.visit_expr(&i.condition);
                let then_state = self.run_branch(|s| s.visit_scope(&i.then_block));
                // An arm that leaves the join — `return` / `throw`, or a
                // terminal `break` / `continue` to an enclosing loop — never
                // reaches the code after the `if`, so it must not constrain
                // the merge (else a `break`/`continue` arm spuriously drops a
                // local the surviving arm did assign → false E0010).
                let then_div = arm_leaves_join(&i.then_block);

                // Build the else arm's post-state and divergence. The
                // `else if` chain is itself an `if` statement; recurse
                // through the same join logic by visiting it as a stmt.
                let (else_state, else_div) = match (i.else_block(), i.else_if()) {
                    (Some(b), _) => (self.run_branch(|s| s.visit_scope(b)), arm_leaves_join(b)),
                    (None, Some(ei)) => {
                        (self.run_branch(|s| s.visit_stmt(ei)), stmt_leaves_join(ei))
                    }
                    // No else: the fall-through arm assigns nothing and
                    // never diverges, so the join can't gain any local.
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
            HirStmtKind::While(w) => {
                self.visit_expr(&w.condition);
                // Body may run zero times: its assignments do not
                // survive to the post-loop state.
                let _ = self.run_branch(|s| s.visit_scope(&w.body));
            }
            HirStmtKind::DoWhile(dw) => {
                // Body runs at least once, so its assignments normally survive
                // — unless a `break`/`continue` on that first iteration skips a
                // tail assignment. When either can fire, discard the body's
                // assignments (conservative: E0010 may fire on otherwise-valid
                // code, never treats an unassigned local as definitely
                // assigned). A jump-free body threads straight through.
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
                // Body + update run only when the loop is entered; a
                // zero-iteration loop assigns nothing post-loop. The
                // update clause executes *after* the body each iteration,
                // so walk it after the body — a read in the update sees
                // the body's assignments (avoids a false-positive E0010).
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
            // `defer` runs its body at scope exit, after the rest of the
            // scope has executed (and possibly assigned the local). A read
            // inside a deferred body therefore observes the exit-time
            // assignment set, which this in-order walk has not reached yet.
            // The body is checked against `assigned_anywhere` (every local
            // assigned somewhere in the function): a read of a local assigned
            // later in the scope is not flagged (no false positive), while a
            // read of a local never assigned on any path still fires E0010.
            // The body's own assignments do not leak into the main flow.
            HirStmtKind::Defer(inner) => {
                let baseline = self.assigned_anywhere.clone();
                let saved = std::mem::replace(&mut self.assigned, baseline);
                self.visit_stmt(inner);
                self.assigned = saved;
            }
            // `try { … } catch … finally { … }` — a branch join. A throw can
            // occur at any point in the try body, so its assignments are only
            // guaranteed on the normal-completion path and must NOT survive
            // the join on their own. Each catch handler is entered *on* a
            // throw that may precede any try assignment, so it is played from
            // the pre-try state. The join keeps only locals assigned on every
            // falling-through path (try-fallthrough ∩ each catch-fallthrough);
            // a try-only assignment is dropped because the catches lack it.
            // `finally` runs on every exit path, so it threads straight over
            // the post-join state.
            HirStmtKind::TryCatch(tc) => {
                let try_state = self.run_branch(|s| s.visit_scope(&tc.try_block));
                let mut survivors = Vec::new();
                if !arm_leaves_join(&tc.try_block) {
                    survivors.push(try_state);
                }
                // `run_branch` restored `self.assigned` to the pre-try state,
                // so each catch is naturally played from it.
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
            // Every other statement either holds no branch join or is a
            // straight-line carrier; the default walk descends into its
            // sub-expressions, which is where reads / assigns surface.
            // Enumerated (not `_`) so a NEW branch-joining statement can't be
            // silently walked straight-line — which would miss the join and
            // let a partially-assigned local read as definitely-assigned
            // (the E0010 the codegen ICE this rule guards depends on).
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::SuperCall(_)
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
            | HirStmtKind::Error => axle_hir::visitor::walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Local(id) => self.read_local(*id, expr.span),
            HirExprKind::Assign(a) => {
                self.visit_expr(&a.value);
                self.visit_assign_target(&a.target);
            }
            // Compound / increment read-then-write. Treated as a
            // definition (not flagged) to stay conservative: a missed
            // diagnostic here is the safe direction, and the codegen
            // ICE this rule guards is the *pure read* path only.
            HirExprKind::Compound(c) => {
                self.visit_expr(&c.value);
                self.visit_assign_target(&c.target);
            }
            HirExprKind::IncDec(d) => self.visit_assign_target(&d.target),
            HirExprKind::Ternary(c) => {
                self.visit_expr(&c.cond);
                let then_state = self.run_branch(|s| s.visit_expr(&c.then_expr));
                let else_state = self.run_branch(|s| s.visit_expr(&c.else_expr));
                self.join(vec![then_state, else_state]);
            }
            HirExprKind::Match(m) => {
                self.visit_expr(&m.scrutinee);
                let mut survivors = Vec::with_capacity(m.arms.len() + 1);
                for arm in &m.arms {
                    let arm_state = self.run_branch(|s| {
                        if let Some(guard) = &arm.guard {
                            s.visit_expr(guard);
                        }
                        s.visit_expr(&arm.body);
                    });
                    survivors.push(arm_state);
                }
                // A `match` need not be exhaustive at this stage, so a
                // value can fall through every arm: keep the pre-match
                // state as a non-assigning survivor to stay safe.
                survivors.push(self.assigned.clone());
                self.join(survivors);
            }
            // `a && b` / `a || b` short-circuit: the LHS always runs, the RHS
            // only when the LHS doesn't decide the result. An assignment in
            // the RHS is therefore conditional — play the RHS as a branch and
            // join with the RHS-skipped (LHS-only) state so a local assigned
            // only in `a && (x = 1)` is NOT assumed assigned afterwards.
            HirExprKind::LogicBinary(b) => {
                self.visit_expr(&b.lhs);
                let rhs_state = self.run_branch(|s| s.visit_expr(&b.rhs));
                let lhs_only = self.assigned.clone();
                self.join(vec![lhs_only, rhs_state]);
            }
            // `a ?? b` — the RHS is evaluated only when the LHS is null, so
            // its assignments are conditional exactly like the `&&`/`||` RHS.
            HirExprKind::NullCoalesce(nc) => {
                self.visit_expr(&nc.lhs);
                let rhs_state = self.run_branch(|s| s.visit_expr(&nc.rhs));
                let lhs_only = self.assigned.clone();
                self.join(vec![lhs_only, rhs_state]);
            }
            // Every other expression kind is straight-line: descend via the
            // default exhaustive walk. Enumerated (not `_`) so a NEW
            // branch-joining expression can't be walked straight-line and
            // over-approximate the assigned set, masking an E0010.
            HirExprKind::IntLiteral(_)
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
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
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
            | HirExprKind::Error => walk_hir_expr(self, expr),
        }
    }
}

impl<'a> DefiniteAssignment<'a> {
    /// Define the target of an assignment / compound-assign / inc-dec: a
    /// bare local is marked assigned; any other lvalue (`field`, `index`,
    /// `deref`) is a define-through-a-place whose receiver / index are
    /// *reads*, visited as expressions. "Assign target" and "define" are
    /// the same operation here — a compound or inc-dec conservatively
    /// counts as a definition of the bare local it names.
    fn visit_assign_target(&mut self, target: &HirLValue) {
        match target {
            HirLValue::Local(id) => self.mark_assigned(*id),
            HirLValue::Param(_) | HirLValue::Error => {}
            HirLValue::Field { receiver, .. } => self.visit_expr(receiver),
            HirLValue::Index { receiver, idx, .. } => {
                self.visit_expr(receiver);
                self.visit_expr(idx);
            }
            HirLValue::Deref(inner) => self.visit_expr(inner),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAssignExpr, HirBlock, HirExpr, HirFunction, HirIfStmt, HirLocal, HirNodeId,
        HirType, HirVariableDecl,
    };

    fn sp() -> Span {
        Span::dummy()
    }

    fn local(name: &str, id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: name.into(),
            ty: HirType::I32,
            span: sp(),
            ..Default::default()
        }
    }

    /// `let <name> : i32;` — declared, no initialiser.
    fn uninit_decl(name: &str, id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: name.into(),
                ty: HirType::I32,
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn int_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn read_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `<name> = <value>;` to a bare local.
    fn assign_local(id: u32, value: HirExpr) -> HirStmt {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    fn ret(value: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(value)), sp())
    }

    fn fun(stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(stmts, sp()),
            locals,
            span: sp(),
            ..Default::default()
        }
    }

    fn run(stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        check_function(&fun(stmts, locals), &mut errors);
        errors
    }

    /// `let x : i32; return x;` — read before any assignment fires
    /// E0010 (the ICE the rule replaces with a clean diagnostic).
    #[test]
    fn test_definite_assignment_read_before_init_reports_e0010() {
        let errs = run(
            vec![uninit_decl("x", 0), ret(read_local(0))],
            vec![local("x", 0)],
        );
        assert_eq!(errs.len(), 1, "got {:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0010);
        assert!(
            errs[0].message.contains('x'),
            "message names the local: {:?}",
            errs[0]
        );
    }

    /// `let x : i32; x = 5; return x;` — assigned before the read,
    /// so the read is clean. (The valid counter-example.)
    #[test]
    fn test_definite_assignment_assign_then_read_is_silent() {
        let errs = run(
            vec![
                uninit_decl("x", 0),
                assign_local(0, int_lit(5)),
                ret(read_local(0)),
            ],
            vec![local("x", 0)],
        );
        assert!(
            errs.is_empty(),
            "assigned before read must pass, got {:?}",
            errs
        );
    }

    /// `let x : i32 = 0; return x;` — an initialiser makes the local
    /// untracked, so no diagnostic.
    #[test]
    fn test_definite_assignment_initialised_decl_is_silent() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int_lit(0)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let errs = run(vec![decl, ret(read_local(0))], vec![local("x", 0)]);
        assert!(
            errs.is_empty(),
            "initialised local must pass, got {:?}",
            errs
        );
    }

    /// `let x : i32; if c { x = 1; } else { x = 2; } return x;` —
    /// assigned on every branch, so the merged read is clean. The
    /// key conservatism test: both arms join to "assigned".
    #[test]
    fn test_definite_assignment_conditional_init_both_branches_is_silent() {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![assign_local(0, int_lit(1))], sp()),
                else_arm: Some(axle_hir::HirElse::Block(HirBlock::new(
                    vec![assign_local(0, int_lit(2))],
                    sp(),
                ))),
            }),
            sp(),
        );
        let errs = run(
            vec![uninit_decl("x", 0), if_stmt, ret(read_local(0))],
            vec![local("x", 0)],
        );
        assert!(
            errs.is_empty(),
            "init on both branches must pass, got {:?}",
            errs
        );
    }

    /// `let x : i32; if c { x = 1; } return x;` — only the `then`
    /// arm assigns; the fall-through path leaves `x` unassigned, so
    /// the merged read fires E0010.
    #[test]
    fn test_definite_assignment_conditional_init_one_branch_reports_e0010() {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![assign_local(0, int_lit(1))], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let errs = run(
            vec![uninit_decl("x", 0), if_stmt, ret(read_local(0))],
            vec![local("x", 0)],
        );
        assert_eq!(errs.len(), 1, "got {:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0010);
    }

    /// `let x : i32; if c { x = 1; } else { return 0; } return x;` —
    /// the `else` arm diverges (returns), so it drops out of the
    /// join; the only surviving path assigned `x`. Clean.
    #[test]
    fn test_definite_assignment_diverging_branch_drops_from_join() {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![assign_local(0, int_lit(1))], sp()),
                else_arm: Some(axle_hir::HirElse::Block(HirBlock::new(
                    vec![ret(int_lit(0))],
                    sp(),
                ))),
            }),
            sp(),
        );
        let errs = run(
            vec![uninit_decl("x", 0), if_stmt, ret(read_local(0))],
            vec![local("x", 0)],
        );
        assert!(
            errs.is_empty(),
            "diverging else must drop from the join, got {:?}",
            errs
        );
    }

    /// A read is reported once per local even when the local is read
    /// twice unassigned — no cascade.
    #[test]
    fn test_definite_assignment_reports_each_local_once() {
        let errs = run(
            vec![
                uninit_decl("x", 0),
                HirStmt::new(HirStmtKind::Expression(read_local(0)), sp()),
                ret(read_local(0)),
            ],
            vec![local("x", 0)],
        );
        assert_eq!(errs.len(), 1, "one diag per local, got {:?}", errs);
    }

    // ── end-to-end through the real front-end (source → E0010) ───────────
    //
    // The hand-built-HIR tests above prove the dataflow's join logic in
    // isolation; these go through the real lexer/parser/sema pipeline so a
    // surface-syntax construct (`&&`, `??`, `try/catch`, `match`, `defer`)
    // is proven to lower into the HIR shape the dataflow actually expects
    // (CLAUDE.md's warning that a hand-built-HIR test only proves agreement
    // with one's own model of sema, not sema itself).

    fn codes_of(errs: &[SemanticError]) -> Vec<ErrorCode> {
        errs.iter().map(|e| e.code).collect()
    }

    /// `c && (x = 1)` — the RHS of a short-circuit `&&` runs only when the
    /// LHS is true, so a read past the expression sees `x` unassigned on
    /// the LHS-false path. Must fire E0010, not be masked by a
    /// straight-line walk of the RHS.
    #[test]
    fn test_definite_assignment_shortcircuit_and_rhs_only_assign_reports_e0010() {
        let src = "\
fn choose(c : bool) : i32 {\n\
    let x : i32;\n\
    let ok : bool = c && ((x = 1) > 0);\n\
    if (ok) { return 1; }\n\
    return x;\n\
}\n\
";
        let errs = crate::tests::analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `c ?? (x = 1)` — the RHS of `??` runs only when the LHS is `null`,
    /// exactly like the `&&`/`||` RHS: a read past it is not definitely
    /// assigned.
    #[test]
    fn test_definite_assignment_nullcoalesce_rhs_only_assign_reports_e0010() {
        let src = "\
fn choose(c : i32 | null) : i32 {\n\
    let x : i32;\n\
    let ok : i32 = c ?? (x = 1);\n\
    return x;\n\
}\n\
";
        let errs = crate::tests::analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `try { x = 1; } catch { }` — a throw can occur at any point inside
    /// the try body, so the assignment is only guaranteed on the
    /// normal-completion path; the catch handler runs from the pre-try
    /// state. The join must not let the try-only assignment survive.
    #[test]
    fn test_definite_assignment_try_only_assign_reports_e0010() {
        let src = "\
exception Boom : IOException {}\n\
fn attempt() : i32 {\n\
    let x : i32;\n\
    try {\n\
        x = 1;\n\
    } catch e : Boom {\n\
    }\n\
    return x;\n\
}\n\
";
        let errs = crate::tests::analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `try { x = 1; } catch { x = 2; }` — every path through the
    /// try/catch assigns `x`, so the join keeps it: no diagnostic. Pairs
    /// with the try-only-assign case above as the valid counter-example.
    #[test]
    fn test_definite_assignment_try_and_catch_both_assign_is_silent() {
        let src = "\
exception Boom : IOException {}\n\
fn attempt() : i32 {\n\
    let x : i32;\n\
    try {\n\
        x = 1;\n\
    } catch e : Boom {\n\
        x = 2;\n\
    }\n\
    return x;\n\
}\n\
";
        let hir = crate::tests::analyze_code(src);
        assert!(
            hir.is_ok(),
            "assigned on every try/catch path must pass, got {:?}",
            hir.err()
        );
    }

    /// `match n { v if v > 0 => (x = 1), _ => (x = 2) }` — every arm
    /// assigns `x`, but sema keeps the pre-match state as an extra
    /// non-assigning survivor (a `match` need not be proven exhaustive at
    /// this stage), so the post-match read is still flagged. Locks the
    /// documented over-approximation rather than letting it silently
    /// tighten into a false negative.
    #[test]
    fn test_definite_assignment_match_every_arm_assigns_still_reports_e0010() {
        let src = "\
fn choose(n : i32) : i32 {\n\
    let x : i32;\n\
    let dummy : i32 = match n {\n\
        v if v > 0 => (x = 1),\n\
        _ => (x = 2),\n\
    };\n\
    return x;\n\
}\n\
";
        let errs = crate::tests::analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `defer sink = x;` reads `x` before the scope's own `x = 5;`
    /// textually runs — but a `defer` body executes at scope exit, so it
    /// observes the whole-function `assigned_anywhere` baseline, not the
    /// in-order state at its own position. Must NOT fire E0010.
    #[test]
    fn test_definite_assignment_defer_read_of_later_assigned_is_silent() {
        let src = "\
fn f() : i32 {\n\
    let x : i32;\n\
    let sink : i32 = 0;\n\
    defer sink = x;\n\
    x = 5;\n\
    return sink;\n\
}\n\
";
        let hir = crate::tests::analyze_code(src);
        assert!(
            hir.is_ok(),
            "a defer read of a locally-later-assigned local must pass, got {:?}",
            hir.err()
        );
    }

    /// `defer sink = x;` where `x` is never assigned anywhere in the
    /// function — the `assigned_anywhere` baseline is empty for `x`, so
    /// the defer read is a genuine E0010. The true-positive twin of the
    /// previous test.
    #[test]
    fn test_definite_assignment_defer_read_of_never_assigned_reports_e0010() {
        let src = "\
fn f() : i32 {\n\
    let x : i32;\n\
    let sink : i32 = 0;\n\
    defer sink = x;\n\
    return sink;\n\
}\n\
";
        let errs = crate::tests::analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `while (c) { x = 1; }` — the body may run zero times, so its
    /// assignment never survives to the post-loop state even though the
    /// loop, textually, always contains the assignment.
    #[test]
    fn test_definite_assignment_while_body_assign_does_not_survive_loop() {
        let src = "\
fn f(c : bool) : i32 {\n\
    let x : i32;\n\
    while (c) {\n\
        x = 1;\n\
    }\n\
    return x;\n\
}\n\
";
        let errs = crate::tests::analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }
}

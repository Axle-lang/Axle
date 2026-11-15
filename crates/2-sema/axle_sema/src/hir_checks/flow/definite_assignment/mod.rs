//! **E0010** read of a possibly-uninitialized local.
//!
//! A local declared without an initialiser (`let x : T;`) and *read* on a path
//! that reaches the read without an assignment parses and lowers cleanly, then
//! trips a codegen `internal_err` on its `Direct` slot. This pass turns that ICE
//! into a `compile_fail` and the codegen message into an unreachable invariant.
//!
//! ## Soundness contract
//!
//! Refuses a read that **some** path reaches unassigned: the forward dataflow
//! carries the locals "definitely assigned so far" and keeps the **intersection**
//! at a join, so one unassigned path is enough. An arm leaving the join
//! (`return`, `throw`, a terminal `break` / `continue`) does not constrain it.
//! A loop body that may run zero times contributes no post-loop assignment; a
//! `do-while` body runs once unless it can break or continue first. Both
//! approximations refuse some valid programs, and never accept an unassigned read.
//!
//! Only locals declared without an initialiser **and** of an SSA-fitting scalar
//! or pointer type are tracked: exactly the bindings `slot_class` can downgrade
//! to `Direct`, the one shape codegen requires an initialiser for. An aggregate
//! is a materialised buffer, never an ICE. A local whose address is taken is
//! dropped: a flow-only read could misjudge an assignment through the escaped
//! pointer. Each tracked local is reported at most once.

mod assign_target;
mod collect;

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    visitor, HirBlock, HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind, LocalId,
};

use crate::error::SemanticError;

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
    /// Flag a read of `id` when it is tracked and not yet proven assigned; once
    /// per local.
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

    /// The post-state of one branch arm, run over a clone so the sibling arm
    /// starts from the same set.
    fn run_branch(&mut self, body: impl FnOnce(&mut Self)) -> HashSet<LocalId> {
        let saved = self.assigned.clone();
        body(self);
        mem::replace(&mut self.assigned, saved)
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

    /// Join the surviving branch post-states: assigned after the merge only when
    /// every survivor assigned it. A diverging arm is passed out.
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

                // A diverging arm never reaches the merge and must not constrain it.
                let then_div = i.then_block.leaves_join();

                // An `else if` is itself an `if` statement: recurse through the same join.
                let (else_state, else_div) = match (i.else_block(), i.else_if()) {
                    (Some(b), _) => (self.run_branch(|s| s.visit_scope(b)), b.leaves_join()),
                    (None, Some(ei)) => (self.run_branch(|s| s.visit_stmt(ei)), ei.leaves_join()),

                    // No else: the fall-through arm assigns nothing and never diverges.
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
                // A `break`/`continue` on the first iteration can skip a tail
                // assignment, so the body's assignments are then discarded
                // (E0010 may fire on valid code, never the reverse).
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

                // Body and update run only when entered; the update sees the body's assignments.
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

            // `defer` runs at scope exit: checked against `assigned_anywhere`, so a
            // local assigned later is fine, one never assigned still fires, and the
            // body's assignments do not leak into the main flow.
            HirStmtKind::Defer(inner) => {
                let baseline = self.assigned_anywhere.clone();
                let saved = mem::replace(&mut self.assigned, baseline);
                self.visit_stmt(inner);
                self.assigned = saved;
            }

            // A branch join: a throw may precede any try assignment, so each catch
            // starts from the pre-try state; `finally` runs on every exit and
            // threads over the post-join state.
            HirStmtKind::TryCatch(tc) => {
                let try_state = self.run_branch(|s| s.visit_scope(&tc.try_block));
                let mut survivors = Vec::new();
                if !tc.try_block.leaves_join() {
                    survivors.push(try_state);
                }

                // `run_branch` restored the pre-try state.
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

            // Enumerated, not `_`: a new branch-joining statement must not be walked
            // straight-line and read a partial assignment as definite.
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
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::SuperCall(_)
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
            HirExprKind::Local(id) => self.read_local(*id, expr.span),
            HirExprKind::Assign(a) => {
                self.visit_expr(&a.value);
                self.visit_assign_target(&a.target);
            }

            // Treated as a definition: the ICE this rule guards is the pure-read path only.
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

                // A `match` may fall through every arm: the pre-match state survives.
                survivors.push(self.assigned.clone());
                self.join(survivors);
            }

            // Short-circuit: the RHS assignment is conditional, joined with the LHS-only state.
            HirExprKind::LogicBinary(b) => {
                self.visit_expr(&b.lhs);
                let rhs_state = self.run_branch(|s| s.visit_expr(&b.rhs));
                let lhs_only = self.assigned.clone();
                self.join(vec![lhs_only, rhs_state]);
            }

            // The RHS runs only when the LHS is null: conditional like `&&`.
            HirExprKind::NullCoalesce(nc) => {
                self.visit_expr(&nc.lhs);
                let rhs_state = self.run_branch(|s| s.visit_expr(&nc.rhs));
                let lhs_only = self.assigned.clone();
                self.join(vec![lhs_only, rhs_state]);
            }

            // Enumerated, not `_`: a new branch-joining expression must not
            // over-approximate the assigned set and mask an E0010.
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
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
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

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAssignExpr, HirBlock, HirElse, HirExpr, HirFunction, HirFunctionKind,
        HirIfStmt, HirLValue, HirLocal, HirNodeId, HirType, HirVariableDecl,
    };

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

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
            kind: HirFunctionKind::Free,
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
                else_arm: Some(HirElse::Block(HirBlock::new(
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
                else_arm: Some(HirElse::Block(HirBlock::new(vec![ret(int_lit(0))], sp()))),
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
    // is proven to lower into the HIR shape the dataflow actually expects:
    // a hand-built HIR only proves agreement with one's own model of sema,
    // not with sema.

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
    let mut x : i32;\n\
    let ok : bool = c && ((x = 1) > 0);\n\
    if (ok) { return 1; }\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `c ?? (x = 1)` — the RHS of `??` runs only when the LHS is `null`,
    /// exactly like the `&&`/`||` RHS: a read past it is not definitely
    /// assigned.
    #[test]
    fn test_definite_assignment_nullcoalesce_rhs_only_assign_reports_e0010() {
        let src = "\
fn choose(c : i32 | null) : i32 {\n\
    let mut x : i32;\n\
    let ok : i32 = c ?? (x = 1);\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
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
    let mut x : i32;\n\
    try {\n\
        x = 1;\n\
    } catch e : Boom {\n\
    }\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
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
    let mut x : i32;\n\
    try {\n\
        x = 1;\n\
    } catch e : Boom {\n\
        x = 2;\n\
    }\n\
    return x;\n\
}\n\
";
        let hir = analyze_code(src);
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
    let mut x : i32;\n\
    let dummy : i32 = match n {\n\
        v if v > 0 => (x = 1),\n\
        _ => (x = 2),\n\
    };\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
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
    let mut x : i32;\n\
    let mut sink : i32 = 0;\n\
    defer sink = x;\n\
    x = 5;\n\
    return sink;\n\
}\n\
";
        let hir = analyze_code(src);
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
    let mut x : i32;\n\
    let mut sink : i32 = 0;\n\
    defer sink = x;\n\
    return sink;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }

    /// `while (c) { x = 1; }` — the body may run zero times, so its
    /// assignment never survives to the post-loop state even though the
    /// loop, textually, always contains the assignment.
    #[test]
    fn test_definite_assignment_while_body_assign_does_not_survive_loop() {
        let src = "\
fn f(c : bool) : i32 {\n\
    let mut x : i32;\n\
    while (c) {\n\
        x = 1;\n\
    }\n\
    return x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("must reject the uninit read");
        assert_eq!(codes_of(&errs), vec![ErrorCode::E0010], "{errs:?}");
    }
}

/// Source-level init-before-use, through the real front end.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::{accepts, refusals};

    /// Only the `then` branch assigns, so the fall-through reaches the read with
    /// `x` still unset.
    const ASSIGNED_IN_ONE_BRANCH: &str = r#"
fn pick(flag : bool) : i32 {
    let mut x : i32;
    if (flag) {
        x = 7;
    }
    return x;
}
fn main() : i32 {
    return pick(true);
}
"#;

    const ASSIGNED_IN_BOTH_BRANCHES: &str = r#"
fn pick(flag : bool) : i32 {
    let mut x : i32;
    if (flag) {
        x = 7;
    } else {
        x = 9;
    }
    return x;
}
fn main() : i32 {
    return pick(true);
}
"#;

    const READ_WITH_NO_ASSIGNMENT: &str = r#"
fn read_first() : i32 {
    let mut x : i32;
    return x;
}
fn main() : i32 {
    return read_first();
}
"#;

    const ASSIGNED_BEFORE_THE_READ: &str = r#"
fn assign_then_read() : i32 {
    let mut x : i32;
    x = 4;
    return x;
}
fn main() : i32 {
    return assign_then_read();
}
"#;

    /// The assignment is in the `try` only; a throw before it enters the handler
    /// with `x` unset.
    const ASSIGNED_ONLY_IN_THE_TRY: &str = r#"
exception Boom {}

fn attempt() : i32 {
    let mut x : i32;
    try {
        x = 1;
    } catch e : Boom {
    }
    return x;
}
fn main() : i32 {
    return attempt();
}
"#;

    /// The `else` leaves the function, so only the `then` path reaches the read
    /// and it has assigned `x`.
    const ASSIGNED_OR_RETURNED: &str = r#"
fn pick(c : bool) : i32 {
    let mut x : i32;
    if (c) {
        x = 1;
    } else {
        return 0;
    }
    return x;
}
fn main() : i32 {
    return pick(true);
}
"#;

    #[test]
    fn test_definite_assignment_assigned_in_one_branch_then_read_is_e0010() {
        assert_eq!(refusals(ASSIGNED_IN_ONE_BRANCH), vec![ErrorCode::E0010]);
    }

    #[test]
    fn test_definite_assignment_assigned_in_both_branches_then_read_is_accepted() {
        assert!(
            accepts(ASSIGNED_IN_BOTH_BRANCHES),
            "{:?}",
            refusals(ASSIGNED_IN_BOTH_BRANCHES)
        );
    }

    #[test]
    fn test_definite_assignment_read_with_no_assignment_is_e0010() {
        assert_eq!(refusals(READ_WITH_NO_ASSIGNMENT), vec![ErrorCode::E0010]);
    }

    #[test]
    fn test_definite_assignment_assigned_before_the_read_is_accepted() {
        assert!(
            accepts(ASSIGNED_BEFORE_THE_READ),
            "{:?}",
            refusals(ASSIGNED_BEFORE_THE_READ)
        );
    }

    #[test]
    fn test_definite_assignment_assigned_only_in_try_then_read_is_e0010() {
        assert_eq!(refusals(ASSIGNED_ONLY_IN_THE_TRY), vec![ErrorCode::E0010]);
    }

    #[test]
    fn test_definite_assignment_other_branch_returns_then_read_is_accepted() {
        assert!(
            accepts(ASSIGNED_OR_RETURNED),
            "{:?}",
            refusals(ASSIGNED_OR_RETURNED)
        );
    }
}

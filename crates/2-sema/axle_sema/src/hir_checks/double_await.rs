//! Linear-use analysis for `Task<T>` / `Future<T>` handles
//! (**E0510**).
//!
//! Each future binding (a local or parameter whose declared type
//! is `Task<T>` or `Future<T>`) is a one-shot consumable —
//! the runtime drains the slot on the first `await`. A second
//! await reads through a freed promise and produces undefined
//! behaviour.
//!
//! The walker rides `HirVisit` so every nested control-flow shape
//! (`if`, `while`, `match`, `async block`, …) is covered without
//! a hand-rolled cascade. Await on a Task-typed `Local` /
//! `Param` records the binding id; a second observation on the
//! same id emits E0510 once at the duplicate site (we keep a
//! `(code, span)` set to dedupe across loop fixpoints).
//!
//! Flow-sensitivity is branch-aware: the `awaited` set tracks the
//! bindings awaited on **every** control-flow path reaching the
//! current point. A binding is double-awaited only when it is
//! already in that set — i.e. awaited on all incoming paths.
//! Disjoint branches (`if c { await x } else { await x }`, distinct
//! `match` arms) each start from the pre-branch snapshot and are
//! processed independently, so awaiting the same handle in two
//! mutually-exclusive arms is clean. At the join, the set widens to
//! the intersection of the per-branch results (a binding survives
//! the merge only if it was awaited on every branch — and, for an
//! `if` with no `else`, the implicit fall-through path awaits
//! nothing, so the join collapses to the snapshot). A loop body is
//! replayed once over the same `awaited` state — a second iteration of
//! the same body re-consumes anything the first iteration awaited, so an
//! `await x` inside a loop that runs more than once is a genuine
//! double-await on the freed promise. This is the conservative
//! "descend through the main set, catching `await x` repeated across
//! iterations" rule the runtime contract demands.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind, HirType, PlaceRef,
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum TaskKey {
    Local(u32),
    Param(u32),
}

/// Run the double-await check on every function in `program`.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    super::harness::for_each_user_function(program, errors, check_function);
}

fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    // Pre-index Task-typed locals/params so the walker doesn't
    // have to re-classify on every read.
    let mut future_locals: HashMap<u32, String> = HashMap::new();
    for l in &f.locals {
        if is_future_ty(&l.ty) {
            future_locals.insert(l.id.0, l.name.clone());
        }
    }
    let mut future_params: HashMap<u32, String> = HashMap::new();
    for p in &f.params {
        if is_future_ty(&p.ty) {
            future_params.insert(p.id.0, p.name.clone());
        }
    }
    if future_locals.is_empty() && future_params.is_empty() {
        return;
    }
    let mut visitor = DoubleAwait {
        future_locals: &future_locals,
        future_params: &future_params,
        awaited: HashSet::new(),
        reported: HashSet::new(),
        errors,
    };
    walk_hir_block(&mut visitor, &f.body);
}

fn is_future_ty(ty: &HirType) -> bool {
    matches!(ty, HirType::Task(_) | HirType::Future(_))
}

struct DoubleAwait<'a> {
    future_locals: &'a HashMap<u32, String>,
    future_params: &'a HashMap<u32, String>,
    awaited: HashSet<TaskKey>,
    /// `(TaskKey, span-start, span-end)` triples already reported, so a
    /// loop-body replay (and any other re-traversal of the same await
    /// site) emits each double-await diagnostic exactly once.
    reported: HashSet<(TaskKey, u32, u32)>,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> DoubleAwait<'a> {
    fn classify(&self, place: PlaceRef) -> Option<(TaskKey, String)> {
        match place {
            PlaceRef::Local(id) => self
                .future_locals
                .get(&id.0)
                .map(|n| (TaskKey::Local(id.0), n.clone())),
            PlaceRef::Param(id) => self
                .future_params
                .get(&id.0)
                .map(|n| (TaskKey::Param(id.0), n.clone())),
            _ => None,
        }
    }

    /// Replay a loop body once over the current `awaited` state. The
    /// first pass records every await the body performs; the second pass
    /// then re-observes those same bindings as already-consumed, so an
    /// `await x` inside a loop that may iterate more than once surfaces
    /// E0510. The `reported` dedup keeps a genuine single-iteration
    /// double-await (`{ await x; await x; }`) from being counted twice.
    fn visit_loop_body(&mut self, body: &axle_hir::HirBlock) {
        self.visit_block(body);
        self.visit_block(body);
    }

    /// Walk `body` from the given entry set and return the set of
    /// bindings awaited at its exit. Used to process each arm of a
    /// branching construct in isolation, so an await in one arm does
    /// not poison a sibling arm.
    fn run_branch(
        &mut self,
        entry: &HashSet<TaskKey>,
        body: impl FnOnce(&mut Self),
    ) -> HashSet<TaskKey> {
        let saved = std::mem::replace(&mut self.awaited, entry.clone());
        body(self);
        std::mem::replace(&mut self.awaited, saved)
    }
}

/// Intersection of two awaited-sets — the bindings consumed on *both*
/// incoming paths. A binding survives a control-flow join only when
/// every branch awaited it.
fn intersect(a: &HashSet<TaskKey>, b: &HashSet<TaskKey>) -> HashSet<TaskKey> {
    a.intersection(b).copied().collect()
}

impl<'a> HirVisit for DoubleAwait<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // `if` branches are mutually exclusive: each arm is processed
        // from the same pre-branch snapshot, and the post-`if` set is
        // the intersection of the arms (plus the implicit no-await
        // fall-through path when there is no `else`).
        if let HirStmtKind::If(i) = &stmt.kind {
            self.visit_expr(&i.condition);
            let entry = self.awaited.clone();
            let then_end = self.run_branch(&entry, |v| v.visit_block(&i.then_block));
            let else_end = match (i.else_block(), i.else_if()) {
                (Some(b), _) => self.run_branch(&entry, |v| v.visit_block(b)),
                (None, Some(ei)) => self.run_branch(&entry, |v| v.visit_stmt(ei)),
                // No `else`: the fall-through path awaits nothing, so
                // its exit set is the pre-branch snapshot.
                (None, None) => entry.clone(),
            };
            self.awaited = intersect(&then_end, &else_end);
            return;
        }
        // A loop re-executes its body: an `await x` inside it is a
        // double-await from the second iteration on. Replaying the body
        // once over the same `awaited` state surfaces that re-consume —
        // anything awaited on the first pass is already present on the
        // second, firing E0510 (deduped by the `(code, span)` set so the
        // replay does not double-report a genuine single-iteration await).
        match &stmt.kind {
            HirStmtKind::While(w) => {
                // The condition re-executes before every iteration, so it
                // replays with the body: a handle drained in the condition
                // (`while (t.join() > 0)`) is re-observed as already-consumed on
                // the second evaluation, firing E0510 — matching the body/update
                // replay rather than checking the condition just once.
                for _ in 0..2 {
                    self.visit_expr(&w.condition);
                    self.visit_block(&w.body);
                }
                return;
            }
            HirStmtKind::DoWhile(dw) => {
                // `do { body } while (cond)` runs `body; cond` each iteration;
                // replay the pair so an await in the condition surfaces its
                // second-iteration re-consume (E0510).
                for _ in 0..2 {
                    self.visit_block(&dw.body);
                    self.visit_expr(&dw.condition);
                }
                return;
            }
            HirStmtKind::ForLoop(fl) => {
                // `init` runs exactly once, before the loop.
                if let Some(init) = &fl.init {
                    self.visit_stmt(init);
                }
                // `condition`, `body` and `update` all run on every iteration,
                // so they replay together twice: a handle drained on iteration 1
                // (in the condition like `for (; t.join() > 0 ;)`, the body, or
                // an `update` like `t.join()`) is re-observed as already-consumed
                // on iteration 2 (E0510).
                for _ in 0..2 {
                    if let Some(cond) = &fl.condition {
                        self.visit_expr(cond);
                    }
                    self.visit_block(&fl.body);
                    if let Some(upd) = &fl.update {
                        self.visit_expr(upd);
                    }
                }
                return;
            }
            HirStmtKind::ForOf(fo) => {
                self.visit_expr(&fo.iterable);
                self.visit_loop_body(&fo.body);
                return;
            }
            // Not a loop, so no body replay — plain descent. (`If` was
            // consumed by the branch-join above; listing it here is dead but
            // keeps the match exhaustive.) Enumerated (not `_`) so a NEW loop
            // form can't reach here without a `visit_loop_body` replay — which
            // would miss the second-iteration double-await (E0510).
            HirStmtKind::If(_)
            | HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::TryResources(_)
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
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // Descent is per-arm here, so the hint has to ask for it. The node
            // is minted by a transform and the checks run before those, so
            // nothing reaches this arm today — which is exactly why it must not
            // be the one arm that silently stops the walk.
            HirExprKind::Prefetch(_) => walk_hir_expr(self, expr),
            HirExprKind::Await(a) => {
                // Descend into the awaited sub-expression first so a
                // nested await is observed before this one records.
                self.visit_expr(&a.future);
                if let Some((key, name)) = a.future.as_place().and_then(|p| self.classify(p)) {
                    if !self.awaited.insert(key)
                        && self
                            .reported
                            .insert((key, expr.span.start(), expr.span.end()))
                    {
                        self.errors
                            .push(SemanticError::await_consumed_future(&name, expr.span));
                    }
                }
                self.visit_expr_post(expr);
            }
            // Ternary expression branches are mutually exclusive,
            // exactly like the `if` statement form.
            HirExprKind::Ternary(c) => {
                self.visit_expr(&c.cond);
                let entry = self.awaited.clone();
                let then_end = self.run_branch(&entry, |v| v.visit_expr(&c.then_expr));
                let else_end = self.run_branch(&entry, |v| v.visit_expr(&c.else_expr));
                self.awaited = intersect(&then_end, &else_end);
                self.visit_expr_post(expr);
            }
            // `match` arms are mutually exclusive: each runs from the
            // snapshot taken after the scrutinee, and the join is the
            // intersection across all arms.
            HirExprKind::Match(m) => {
                self.visit_expr(&m.scrutinee);
                let entry = self.awaited.clone();
                let mut joined: Option<HashSet<TaskKey>> = None;
                for arm in &m.arms {
                    let end = self.run_branch(&entry, |v| v.visit_match_arm(arm));
                    joined = Some(match joined {
                        Some(acc) => intersect(&acc, &end),
                        None => end,
                    });
                }
                self.awaited = joined.unwrap_or(entry);
                self.visit_expr_post(expr);
            }
            // Not an await and not a branch-join value form: plain descent.
            // Enumerated (not `_`) so a NEW await-like consumption, or a NEW
            // mutually-exclusive branch form, can't be walked straight-line —
            // which would miscount the awaited set (a missed or spurious
            // E0510).
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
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
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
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
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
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
    use super::*;
    use crate::hir_checks::test_support::fn_with_locals as fn_with;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirAwait, HirExpr, HirExprKind, HirLocal, HirNodeId, HirStmt, HirStmtKind, HirType, LocalId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn future_local(id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("f{}", id),
            ty: HirType::Task(Box::new(HirType::I32)),
            span: sp(),
            ..Default::default()
        }
    }

    fn await_local(id: u32) -> HirExpr {
        await_local_at(id, sp())
    }

    /// Like [`await_local`] but at an explicit span — used where two
    /// distinct await sites must NOT collide in the `reported`
    /// `(key, span)` dedup set (e.g. sibling ternary/match branches built
    /// by hand, which would otherwise share the same dummy span).
    fn await_local_at(id: u32, span: Span) -> HirExpr {
        let fut = HirExpr::new(
            HirNodeId::new(0),
            span,
            HirType::Task(Box::new(HirType::I32)),
            HirExprKind::Local(LocalId::new(id)),
        );
        HirExpr::new(
            HirNodeId::new(0),
            span,
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(fut),
                runtime: axle_hir::AwaitRuntime::Thread,
                unwind: Default::default(),
            }),
        )
    }

    #[test]
    fn double_await_emits_e0510() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Expression(await_local(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(await_local(0)), sp()),
        ];
        let f = fn_with(stmts, vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    #[test]
    fn single_await_is_clean() {
        let stmts = vec![HirStmt::new(HirStmtKind::Expression(await_local(0)), sp())];
        let f = fn_with(stmts, vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    #[test]
    fn awaits_on_distinct_futures_are_clean() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Expression(await_local(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(await_local(1)), sp()),
        ];
        let f = fn_with(stmts, vec![future_local(0), future_local(1)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    fn bool_lit() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn await_stmt(id: u32) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(await_local(id)), sp())
    }

    /// `if c { await x } else { await x }` — the two awaits are on
    /// mutually-exclusive paths, so this must NOT fire E0510 (a
    /// function-global tracker would mis-report it as a double await).
    #[test]
    fn await_in_disjoint_if_branches_is_clean() {
        use axle_hir::stmt::{HirBlock, HirIfStmt};
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: HirBlock::new(vec![await_stmt(0)], sp()),
                else_arm: Some(axle_hir::HirElse::Block(HirBlock::new(
                    vec![await_stmt(0)],
                    sp(),
                ))),
            }),
            sp(),
        );
        let f = fn_with(vec![if_stmt], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    /// `await x; if c { await x }` — `x` is awaited unconditionally
    /// before the branch, so the await inside the branch is a genuine
    /// double-await on every path that enters it.
    #[test]
    fn await_then_await_in_branch_emits_e0510() {
        use axle_hir::stmt::{HirBlock, HirIfStmt};
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: HirBlock::new(vec![await_stmt(0)], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let f = fn_with(vec![await_stmt(0), if_stmt], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    /// `if c { await x } else { await x }; await x` — `x` is awaited
    /// on every path through the `if`, so the trailing await is a
    /// genuine double-await: the branch results must merge (intersect)
    /// to keep `x` consumed past the join.
    #[test]
    fn await_after_both_branches_consume_emits_e0510() {
        use axle_hir::stmt::{HirBlock, HirIfStmt};
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: HirBlock::new(vec![await_stmt(0)], sp()),
                else_arm: Some(axle_hir::HirElse::Block(HirBlock::new(
                    vec![await_stmt(0)],
                    sp(),
                ))),
            }),
            sp(),
        );
        let f = fn_with(vec![if_stmt, await_stmt(0)], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    fn while_loop(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition: bool_lit(),
                body: axle_hir::stmt::HirBlock::new(body, sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// `while (c) { await x; }` — the loop may run more than once, and
    /// the second iteration awaits the already-drained promise. Must
    /// fire E0510 exactly once (the loop-body replay is deduped).
    #[test]
    fn await_in_while_loop_emits_e0510() {
        let f = fn_with(vec![while_loop(vec![await_stmt(0)])], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    /// A single `await x` *outside* any loop stays clean — the loop
    /// detection must not over-fire on straight-line awaits.
    #[test]
    fn await_outside_loop_single_is_clean() {
        let f = fn_with(vec![await_stmt(0)], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    /// `if c { await x }; await x` — `x` is awaited on only one path
    /// through the `if` (the no-`else` fall-through awaits nothing),
    /// so the trailing await is NOT guaranteed to be a second consume
    /// and must stay clean.
    #[test]
    fn await_after_conditional_consume_is_clean() {
        use axle_hir::stmt::{HirBlock, HirIfStmt};
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: HirBlock::new(vec![await_stmt(0)], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let f = fn_with(vec![if_stmt, await_stmt(0)], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    fn do_while_loop(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::DoWhile(axle_hir::HirDoWhileStmt {
                body: axle_hir::stmt::HirBlock::new(body, sp()),
                condition: bool_lit(),
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// `do { await x; } while (c);` — a `do-while` body also replays
    /// (the loop always runs at least once, and may run again), so a
    /// single `await x` inside it is a genuine second-iteration
    /// double-await exactly like `while`.
    #[test]
    fn await_in_do_while_loop_emits_e0510() {
        let f = fn_with(
            vec![do_while_loop(vec![await_stmt(0)])],
            vec![future_local(0)],
        );
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    fn for_loop(update_awaits: bool, body: Vec<HirStmt>) -> HirStmt {
        let update = update_awaits.then(|| await_local(0));
        HirStmt::new(
            HirStmtKind::ForLoop(axle_hir::HirForLoopStmt {
                init: None,
                condition: None,
                update,
                body: axle_hir::stmt::HirBlock::new(body, sp()),
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// `for (;;) { await x; }` — the C-style for-loop body replays twice
    /// exactly like `while`/`do-while`, so a single `await x` inside it
    /// is a second-iteration double-await.
    #[test]
    fn await_in_for_loop_body_emits_e0510() {
        let f = fn_with(
            vec![for_loop(false, vec![await_stmt(0)])],
            vec![future_local(0)],
        );
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    /// `for (; ; t.join()) { }` — the `update` clause runs every
    /// iteration just like the body, so an await there is replayed
    /// exactly like a body await and must also fire E0510.
    #[test]
    fn await_in_for_loop_update_emits_e0510() {
        let f = fn_with(vec![for_loop(true, vec![])], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    fn for_of_loop(body: Vec<HirStmt>) -> HirStmt {
        use axle_hir::stmt::HirForPattern;
        HirStmt::new(
            HirStmtKind::ForOf(axle_hir::HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(99)),
                iterable: bool_lit(),
                body: axle_hir::stmt::HirBlock::new(body, sp()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// `for v of iterable { await x; }` — the for-of body replays like
    /// every other loop shape; a single `await x` inside it is a
    /// second-iteration double-await.
    #[test]
    fn await_in_for_of_loop_emits_e0510() {
        let f = fn_with(
            vec![for_of_loop(vec![await_stmt(0)])],
            vec![future_local(0)],
        );
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    fn ternary_awaiting_both(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Ternary(axle_hir::HirConditional {
                cond: Box::new(bool_lit()),
                // Distinct spans: two hand-built await sites must not
                // collide in the `reported` `(key, span)` dedup set the
                // way two real source awaits never would.
                then_expr: Box::new(await_local_at(id, Span::new(10, 11))),
                else_expr: Box::new(await_local_at(id, Span::new(20, 21))),
            }),
        )
    }

    /// `c ? await x : await x` — the two branches are mutually
    /// exclusive, exactly like an `if`/`else`; awaiting the same future
    /// in both arms must stay clean.
    #[test]
    fn ternary_disjoint_branches_awaiting_same_future_is_clean() {
        let stmt = HirStmt::new(HirStmtKind::Expression(ternary_awaiting_both(0)), sp());
        let f = fn_with(vec![stmt], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    /// `await x; c ? await x : await x` — `x` is awaited unconditionally
    /// before the ternary, so both branches read an already-drained
    /// promise. Must fire E0510 on both arms.
    #[test]
    fn ternary_branches_after_unconditional_await_emit_e0510() {
        let stmt = HirStmt::new(HirStmtKind::Expression(ternary_awaiting_both(0)), sp());
        let f = fn_with(vec![await_stmt(0), stmt], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 2, "{:?}", errors);
        assert!(errors
            .iter()
            .all(|e| e.code == crate::error::ErrorCode::E0510));
    }

    /// `while (t.join() > 0) { }` — the loop *condition* re-executes every
    /// iteration, so awaiting the same future in it drains an already-consumed
    /// promise from the second evaluation on. The condition replays with the
    /// body and fires E0510; before the fix it was visited once and the
    /// double-drain slipped through (a runtime use-after-free with no
    /// diagnostic).
    #[test]
    fn await_in_while_condition_emits_e0510() {
        let while_stmt = HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition: await_local(0),
                body: axle_hir::stmt::HirBlock::new(vec![], sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let f = fn_with(vec![while_stmt], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    /// `for (; t.join() > 0 ;) { }` — same as the `while` condition: the
    /// for-loop condition runs on every iteration, so an await there must
    /// replay and fire E0510, exactly like the `update` clause already does.
    #[test]
    fn await_in_for_condition_emits_e0510() {
        let for_stmt = HirStmt::new(
            HirStmtKind::ForLoop(axle_hir::HirForLoopStmt {
                init: None,
                condition: Some(await_local(0)),
                update: None,
                body: axle_hir::stmt::HirBlock::new(vec![], sp()),
                meta: Default::default(),
            }),
            sp(),
        );
        let f = fn_with(vec![for_stmt], vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }
}

//! Per-function "always throws" analysis + per-`if` cold-arm hints.
//!
//! Targets two LLVM layout hints, both advisory:
//!
//! * The `cold` **function attribute** — [`HirProgram::cold_functions`]
//!   gets every user function the source declares `@heat(cold)`
//!   ([`HirFunction::heat`]), and every one whose body leaves via `throw` on
//!   **every** path (error-reporting helpers like
//!   `fn fail(msg) : void { throw new IllegalStateException(msg); }` that
//!   never return normally). Codegen stamps `cold` on these
//!   (`functions/declare.rs`).
//!
//! * A per-`if` `!prof` **branch weight** — [`HirProgram::cold_if_arms`]
//!   records, keyed by the `if`'s condition node, which arm is provably
//!   always-cold: it leaves via `throw`, **or** unconditionally calls a
//!   `cold_functions` member (transitive coldness), on every path.
//!   Codegen's `stmt::if_stmt` lowering reads it and attaches a
//!   `branch_weights` node steering block layout away from the cold arm.
//!
//! ## Classification rule
//!
//! A block leaves "cold" iff [`block_cold_exit`] is `Some(Exit::Throw)` —
//! the first statement that guarantees a function exit does so via `throw`
//! (or an unconditional call to a cold function), on every path. A
//! guaranteed `return` (or any non-throw exit) before a throw, or a body
//! that can fall through, is **not** cold.
//!
//! Both stamps are conservative by construction: they are advisory, so a
//! miss only forgoes a layout hint, never affects correctness.
//!
//! Function coldness itself sees only a **syntactic** `throw` (the cold set is
//! computed with no transitive input, a single pass with no fixpoint); the
//! per-`if` hint then reads the finished cold set, so a branch that
//! unconditionally calls `fail(...)` is recognised as cold.
//!
//! Every function declared or proven cold, every warm one whose body holds a
//! literal `throw`, and every `if` with a cold arm files one decision-journal
//! line (`verdict`, `journal`); a function that holds no literal `throw` and an
//! `if` with no cold arm are no candidates and file nothing.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, HirNodeId};
#[cfg(test)]
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ColdArm;
#[cfg(test)]
use axle_hir_core::verdict::Heat;

use axle_hir::expr::{HirExpr, HirExprKind};
#[cfg(test)]
use axle_hir::program::HirFunction;
use axle_hir::program::HirProgram;
#[cfg(test)]
use axle_hir::stmt::HirThrowStmt;
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use crate::hir_analyses::relational::leading_fault_guard;

use verdict::{ArmVerdict, ColdWhy, Coldness};

mod journal;
#[cfg(test)]
mod journal_tests;
mod verdict;

/// The schedule row's label, shared by the row and the decision journal.
pub(crate) const PASS_NAME: &str = "cold_fn";

/// Populate `program.cold_functions` (functions that always throw) and
/// `program.cold_if_arms` (per-`if` cold-arm branch hints).
pub(crate) fn run(program: &mut HirProgram) {
    // Function coldness is purely syntactic — an empty cold set means the
    // exit classifier ignores the transitive cold-call rule, so this pass
    // needs no fixpoint.
    let mut cold: HashSet<FunctionId> = HashSet::new();
    for f in program.iter_user_functions() {
        let coldness = Coldness::of(f);
        coldness.file(f);
        if coldness.is_cold() {
            cold.insert(f.id);
        }
    }

    // The per-`if` hints read the *finished* cold set, so a branch whose
    // guaranteed exit is a call to `fail(...)` counts as cold.
    let arms = {
        let mut collector = ColdArmCollector {
            cold: &cold,
            function: None,
            fault_guard: None,
            arms: HashMap::new(),
        };
        for f in program.iter_user_functions() {
            collector.function = Some(f.id);
            collector.fault_guard = leading_fault_guard(f);
            collector.visit_function(f);
        }
        collector.arms
    };

    // Written whole: this pass is each table's only writer and re-derives every
    // entry each run, so a hint for an `if` or a function a rewrite removed must
    // not survive.
    program.set_cold_if_arms(arms);
    program.set_cold_functions(cold);
}

/// How a block / statement leaves the enclosing function, when it does
/// so on every path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    /// Every path exits via `throw` (or an unconditional call to a cold
    /// function, which itself always throws).
    Throw,
    /// Every path exits, but at least one does so without throwing
    /// (a `return`, or a divergent infinite loop).
    Other,
}

/// The exit behaviour of `block`: `Some(Exit::Throw)` when every path
/// leaves cold, `Some(Exit::Other)` when every path exits but not all
/// coldly, `None` when control can fall through the block.
///
/// Scans statements in order: the first one that *guarantees* an exit
/// decides the block's exit kind (subsequent statements are
/// unreachable). If none forces an exit, a **tail expression** that is an
/// unconditional call to a cold function is itself a cold exit (a bare
/// `fail(...)` at the end of a branch lands as the block's tail result,
/// not a statement). Otherwise the block falls through.
fn block_cold_exit(block: &HirBlock, cold: &HashSet<FunctionId>) -> Option<Exit> {
    if let Some(exit) = block.stmts.iter().find_map(|s| stmt_cold_exit(s, cold)) {
        return Some(exit);
    }
    match &block.result {
        Some(tail) if is_cold_call(tail, cold) => Some(Exit::Throw),
        _ => None,
    }
}

fn stmt_cold_exit(stmt: &HirStmt, cold: &HashSet<FunctionId>) -> Option<Exit> {
    match &stmt.kind {
        HirStmtKind::Throw(_) => Some(Exit::Throw),

        // A bare call to a function that itself always throws diverges
        // here, so this arm is cold too (transitive coldness).
        HirStmtKind::Expression(e) if is_cold_call(e, cold) => Some(Exit::Throw),
        HirStmtKind::Return(_) | HirStmtKind::Break | HirStmtKind::Continue => Some(Exit::Other),
        HirStmtKind::Block(b) => block_cold_exit(b, cold),
        HirStmtKind::If(i) => {
            let then_exit = block_cold_exit(&i.then_block, cold);
            let else_exit = match (i.else_block(), i.else_if()) {
                (Some(b), _) => block_cold_exit(b, cold),
                (None, Some(ei)) => stmt_cold_exit(ei, cold),

                // No `else` — the `if` can fall through, so it never
                // guarantees an exit on its own.
                (None, None) => None,
            };
            match (then_exit, else_exit) {
                (Some(Exit::Throw), Some(Exit::Throw)) => Some(Exit::Throw),

                // Both arms exit, but not both coldly → at least one
                // path returns normally.
                (Some(_), Some(_)) => Some(Exit::Other),

                // At least one arm can fall through.
                _ => None,
            }
        }

        // Every other statement either falls through or exits non-fatally,
        // so it does not guarantee a cold exit. Wildcard is deliberate: this
        // is a conservative predicate, not a dispatcher, and a new non-exit
        // `HirStmtKind` defaulting to `None` keeps the answer sound.
        _ => None,
    }
}

/// `true` when `e` is a direct call to a function proven cold (always
/// throws). Method / trait / builtin / indirect targets are treated as
/// non-cold — conservative, so an unrecognised call never fabricates a
/// cold hint.
fn is_cold_call(e: &HirExpr, cold: &HashSet<FunctionId>) -> bool {
    let HirExprKind::Call(c) = &e.kind else {
        return false;
    };
    c.target
        .referenceable_function_id()
        .is_some_and(|fid| cold.contains(&fid))
}

/// Classify which arm of `i` is provably always-cold, given the finished
/// cold-function set and the enclosing function's fault-guard condition (if
/// it has one). Both arms cold, or none, stamps no weight — it would not help
/// either way — and the verdict says which of the two it was.
///
/// A fault guard's then-arm is cold **whatever the fault is**. `relational`
/// already recognises the shape for its elision, on both channels; reading
/// its verdict here is what stops the weight tracking the *spelling* of the
/// exit. `ArrayList.set` was weighted and `ArrayList.get` was not, because
/// one throws and the other returns `null` — the same guard, one of them
/// free to sit in the hot loop's layout.
fn classify_if(
    i: &HirIfStmt,
    cold: &HashSet<FunctionId>,
    fault_guard: Option<HirNodeId>,
) -> ArmVerdict {
    if fault_guard == Some(i.condition.id) {
        return ArmVerdict::Cold {
            arm: ColdArm::Then,
            why: ColdWhy::FaultGuard,
        };
    }
    let then_cold = block_cold_exit(&i.then_block, cold) == Some(Exit::Throw);
    let else_cold = match (i.else_block(), i.else_if()) {
        (Some(b), _) => block_cold_exit(b, cold) == Some(Exit::Throw),
        (None, Some(ei)) => stmt_cold_exit(ei, cold) == Some(Exit::Throw),
        (None, None) => false,
    };
    match (then_cold, else_cold) {
        (true, false) => ArmVerdict::Cold {
            arm: ColdArm::Then,
            why: ColdWhy::LeavesByThrow,
        },
        (false, true) => ArmVerdict::Cold {
            arm: ColdArm::Else,
            why: ColdWhy::LeavesByThrow,
        },
        (true, true) => ArmVerdict::BothCold,
        (false, false) => ArmVerdict::NotACandidate,
    }
}

/// Read-only walker that records, per `if`, which arm is always-cold. It
/// stamps nothing on the HIR nodes — the hint lands in a side map keyed by
/// the condition node id, mirroring `loop_shape`.
struct ColdArmCollector<'a> {
    cold: &'a HashSet<FunctionId>,
    /// The function currently being walked, which every line the walk files
    /// names. Set per function by [`run`].
    function: Option<FunctionId>,
    /// The condition node of the function currently being walked, when its
    /// body opens with a fault-guard clause. Reset per function by [`run`].
    fault_guard: Option<HirNodeId>,
    arms: HashMap<HirNodeId, ColdArm>,
}

impl HirVisit for ColdArmCollector<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::If(i) = &stmt.kind {
            let verdict = classify_if(i, self.cold, self.fault_guard);
            verdict.file(self.function, i.condition.id);
            let arm = verdict.cold_arm();
            if arm != ColdArm::Neither {
                // Key by the condition node so codegen can recover the hint
                // at the `if` lowering site without a new HIR field.
                self.arms.insert(i.condition.id, arm);
            }
        }
        // Descend so nested / `else if`-chained ifs are classified too.
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use axle_hir::expr::HirCallTarget;
    use axle_hir::stmt::{HirElse, HirLoopMeta, HirWhileStmt};

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn cond() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn dummy_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::NullLiteral,
        )
    }

    fn throw() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value: dummy_expr(),
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        )
    }

    fn ret() -> HirStmt {
        HirStmt::new(HirStmtKind::Return(None), sp())
    }

    /// A statement that neither throws nor exits — falls through.
    fn fallthrough() -> HirStmt {
        HirStmt::new(HirStmtKind::Block(HirBlock::new(vec![], sp())), sp())
    }

    /// A call expression to `fid`.
    fn call_expr(fid: FunctionId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: HirCallTarget::Function(fid),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// A bare call statement to `fid`.
    fn call_stmt(fid: FunctionId) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(call_expr(fid)), sp())
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, sp())
    }

    /// A block whose **tail result** (not a statement) is a call to `fid`,
    /// mirroring how sema stores a branch ending in `fail(...)`.
    fn block_with_tail_call(fid: FunctionId) -> HirBlock {
        HirBlock::with_result(vec![], call_expr(fid), sp())
    }

    fn if_stmt(then: HirBlock, els: Option<HirBlock>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond(),
                then_block: then,
                else_arm: els.map(HirElse::Block),
            }),
            sp(),
        )
    }

    fn no_cold() -> HashSet<FunctionId> {
        HashSet::new()
    }

    // ── function coldness (declared) ────────────────────────────────────

    /// `@heat(cold)` alone makes a function cold: its body returns normally, so
    /// the syntactic rule would never catch it.
    #[test]
    fn test_run_declared_cold_function_is_cold_without_a_throw() {
        let f = HirFunction {
            name: "stuff".into(),
            body: HirBlock::new(vec![ret()], sp()),
            span: sp(),
            heat: Heat::Cold,
            ..Default::default()
        };
        let plain = HirFunction {
            name: "plain".into(),
            body: HirBlock::new(vec![ret()], sp()),
            span: sp(),
            ..Default::default()
        };
        let mut program = HirProgram::new();
        let cold = program.push_function(f);
        let warm = program.push_function(plain);
        run(&mut program);
        assert!(program.cold_functions.contains(&cold));
        assert!(!program.cold_functions.contains(&warm));
    }

    // ── function coldness (syntactic throw) ─────────────────────────────

    #[test]
    fn test_block_cold_exit_bare_throw_is_cold() {
        assert_eq!(
            block_cold_exit(&block(vec![throw()]), &no_cold()),
            Some(Exit::Throw)
        );
    }

    #[test]
    fn test_block_cold_exit_bare_return_is_not_cold() {
        assert_eq!(
            block_cold_exit(&block(vec![ret()]), &no_cold()),
            Some(Exit::Other)
        );
    }

    #[test]
    fn test_block_cold_exit_statement_before_throw_still_cold() {
        assert_eq!(
            block_cold_exit(&block(vec![fallthrough(), throw()]), &no_cold()),
            Some(Exit::Throw)
        );
    }

    #[test]
    fn test_block_cold_exit_if_both_arms_throw_is_cold() {
        let s = if_stmt(block(vec![throw()]), Some(block(vec![throw()])));
        assert_eq!(
            block_cold_exit(&block(vec![s]), &no_cold()),
            Some(Exit::Throw)
        );
    }

    #[test]
    fn test_block_cold_exit_if_one_arm_returns_is_not_cold() {
        let s = if_stmt(block(vec![throw()]), Some(block(vec![ret()])));
        assert_eq!(
            block_cold_exit(&block(vec![s]), &no_cold()),
            Some(Exit::Other)
        );
    }

    #[test]
    fn test_block_cold_exit_guarded_throw_then_return_is_not_cold() {
        // `if (c) { throw; } return;` — the `if` has no `else`, so it falls
        // through to the `return`: a normal exit exists.
        let guard = if_stmt(block(vec![throw()]), None);
        assert_eq!(
            block_cold_exit(&block(vec![guard, ret()]), &no_cold()),
            Some(Exit::Other)
        );
    }

    #[test]
    fn test_block_cold_exit_empty_body_falls_through() {
        assert_eq!(block_cold_exit(&block(vec![]), &no_cold()), None);
    }

    // ── transitive coldness (call to a cold fn) ─────────────────────────

    #[test]
    fn test_stmt_cold_exit_call_to_cold_fn_is_cold() {
        let fid = FunctionId::new(7);
        let cold: HashSet<_> = [fid].into_iter().collect();
        assert_eq!(stmt_cold_exit(&call_stmt(fid), &cold), Some(Exit::Throw));
    }

    #[test]
    fn test_stmt_cold_exit_call_to_non_cold_fn_falls_through() {
        // The same call, but the callee is not in the cold set → the
        // statement returns normally, so it does not guarantee an exit.
        let fid = FunctionId::new(7);
        assert_eq!(stmt_cold_exit(&call_stmt(fid), &no_cold()), None);
    }

    #[test]
    fn test_block_cold_exit_tail_call_to_cold_fn_is_cold() {
        // `{ fail(); }` lands with `fail()` as the block's tail *result*,
        // not a statement — the branch is still cold.
        let fid = FunctionId::new(7);
        let cold: HashSet<_> = [fid].into_iter().collect();
        assert_eq!(
            block_cold_exit(&block_with_tail_call(fid), &cold),
            Some(Exit::Throw)
        );
    }

    #[test]
    fn test_block_cold_exit_tail_call_to_non_cold_fn_falls_through() {
        let fid = FunctionId::new(7);
        assert_eq!(
            block_cold_exit(&block_with_tail_call(fid), &no_cold()),
            None
        );
    }

    // ── per-`if` arm classification ─────────────────────────────────────

    #[test]
    fn test_classify_if_else_throws_marks_else_cold() {
        let HirStmtKind::If(i) = &if_stmt(block(vec![ret()]), Some(block(vec![throw()]))).kind
        else {
            unreachable!("if_stmt builds an If");
        };
        assert_eq!(classify_if(i, &no_cold(), None).cold_arm(), ColdArm::Else);
    }

    #[test]
    fn test_classify_if_then_calls_cold_fn_marks_then_cold() {
        // Bare `if (c) { fail(); }` where `fail` is cold → the then arm is
        // transitively cold; the (absent) else edge stays hot. The call
        // lands as the then block's tail result (the shape sema produces).
        let fid = FunctionId::new(3);
        let cold: HashSet<_> = [fid].into_iter().collect();
        let HirStmtKind::If(i) = &if_stmt(block_with_tail_call(fid), None).kind else {
            unreachable!("if_stmt builds an If");
        };
        assert_eq!(classify_if(i, &cold, None).cold_arm(), ColdArm::Then);
    }

    #[test]
    fn test_classify_if_both_arms_throw_is_neither() {
        // Both cold → a weight helps neither side.
        let HirStmtKind::If(i) = &if_stmt(block(vec![throw()]), Some(block(vec![throw()]))).kind
        else {
            unreachable!("if_stmt builds an If");
        };
        assert_eq!(classify_if(i, &no_cold(), None), ArmVerdict::BothCold);
    }

    #[test]
    fn test_classify_if_neutral_branch_is_neither() {
        let HirStmtKind::If(i) = &if_stmt(block(vec![ret()]), Some(block(vec![ret()]))).kind else {
            unreachable!("if_stmt builds an If");
        };
        assert_eq!(classify_if(i, &no_cold(), None), ArmVerdict::NotACandidate);
    }

    // ── the fault-guard rule ────────────────────────────────────────────

    /// `fn f(…) : T | null { if (P) { return null } … }` — the guard's
    /// then-arm exits by `return`, so the exit classifier calls it
    /// `Exit::Other` and would leave it unweighted. It is the function's
    /// fault path, and a fault path is cold whatever it returns.
    #[test]
    fn test_run_weights_a_null_returning_fault_guard_cold() {
        let guard = if_stmt(
            block(vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Nullable(Box::new(HirType::I32)),
                    HirExprKind::NullLiteral,
                ))),
                sp(),
            )]),
            None,
        );
        let HirStmtKind::If(inner) = &guard.kind else {
            unreachable!("if_stmt builds an If");
        };
        let cond_id = inner.condition.id;
        let f = HirFunction {
            name: "get".into(),
            return_type: HirType::Nullable(Box::new(HirType::I32)),
            body: HirBlock::new(vec![guard, ret()], sp()),
            span: sp(),
            ..Default::default()
        };
        let mut program = HirProgram::new();
        program.push_function(f);
        run(&mut program);
        assert_eq!(
            program.cold_if_arms.get(&cond_id),
            Some(&ColdArm::Then),
            "a `return null` fault guard is as cold as a throwing one",
        );
    }

    /// The bound on the rule: a `return null` that is **not** the leading
    /// guard clause is an ordinary early return, and stays unweighted.
    /// Recognising every null-returning branch as cold would weight the
    /// common `if (x == null) { return null }` propagation in a hot path.
    #[test]
    fn test_run_leaves_a_non_leading_null_return_unweighted() {
        let guard = if_stmt(
            block(vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Nullable(Box::new(HirType::I32)),
                    HirExprKind::NullLiteral,
                ))),
                sp(),
            )]),
            None,
        );
        let HirStmtKind::If(inner) = &guard.kind else {
            unreachable!("if_stmt builds an If");
        };
        let cond_id = inner.condition.id;
        let f = HirFunction {
            name: "g".into(),
            return_type: HirType::Nullable(Box::new(HirType::I32)),
            // `fallthrough()` ahead of it, so the guard is not statement 0.
            body: HirBlock::new(vec![fallthrough(), guard, ret()], sp()),
            span: sp(),
            ..Default::default()
        };
        let mut program = HirProgram::new();
        program.push_function(f);
        run(&mut program);
        assert_eq!(
            program.cold_if_arms.get(&cond_id),
            None,
            "only the leading guard clause is the function's fault path",
        );
    }

    /// `if (c) { … } else if (d) { … }` — the chained `if` is the `else` arm.
    fn else_if_stmt(then: HirBlock, next: HirStmt) -> HirStmt {
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond(),
                then_block: then,
                else_arm: Some(HirElse::ElseIf(Box::new(next))),
            }),
            sp(),
        )
    }

    /// Every link of an `else if` chain exits by `throw`, so the chain is cold.
    #[test]
    fn test_block_cold_exit_else_if_chain_of_throws_is_cold() {
        let chained = else_if_stmt(
            block(vec![throw()]),
            if_stmt(block(vec![throw()]), Some(block(vec![throw()]))),
        );
        assert_eq!(
            block_cold_exit(&block(vec![chained]), &no_cold()),
            Some(Exit::Throw)
        );
    }

    /// The `else if` arm is read as a cold arm when it always throws, while the
    /// returning `then` arm stays hot.
    #[test]
    fn test_classify_else_if_arm_throwing_marks_else_cold() {
        let chained = else_if_stmt(
            block(vec![ret()]),
            if_stmt(block(vec![throw()]), Some(block(vec![throw()]))),
        );
        let HirStmtKind::If(i) = &chained.kind else {
            unreachable!("else_if_stmt builds an If");
        };
        assert_eq!(classify_if(i, &no_cold(), None).cold_arm(), ColdArm::Else);
    }

    /// A function that throws only on one path returns normally on the other, so
    /// it must not be stamped cold.
    #[test]
    fn test_run_conditionally_throwing_function_is_not_cold() {
        let mut program = HirProgram::new();
        let id = program.push_function(HirFunction {
            name: "maybe".into(),
            body: HirBlock::new(vec![if_stmt(block(vec![throw()]), None), ret()], sp()),
            span: sp(),
            ..Default::default()
        });
        run(&mut program);
        assert!(!program.cold_functions.contains(&id));
    }

    /// A `throw` under a nested block still exits on every path, so the function
    /// is cold.
    #[test]
    fn test_run_throw_under_a_nested_block_makes_function_cold() {
        let mut program = HirProgram::new();
        let id = program.push_function(HirFunction {
            name: "nested".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Block(block(vec![throw()])), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        run(&mut program);
        assert!(program.cold_functions.contains(&id));
    }

    /// An `if` whose two arms both throw leaves the function on every path.
    #[test]
    fn test_run_if_with_both_arms_throwing_makes_function_cold() {
        let mut program = HirProgram::new();
        let id = program.push_function(HirFunction {
            name: "either".into(),
            body: HirBlock::new(
                vec![if_stmt(block(vec![throw()]), Some(block(vec![throw()])))],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        run(&mut program);
        assert!(program.cold_functions.contains(&id));
    }

    /// `if (c) { return 5; }` as the leading statement is an ordinary early
    /// return, not a fault: only a null or a `throw` is the fault path.
    #[test]
    fn test_run_leading_value_return_is_not_a_fault_guard() {
        let value = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(5),
        );
        let guard = if_stmt(
            block(vec![HirStmt::new(HirStmtKind::Return(Some(value)), sp())]),
            None,
        );
        let HirStmtKind::If(inner) = &guard.kind else {
            unreachable!("if_stmt builds an If");
        };
        let cond_id = inner.condition.id;
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "get".into(),
            body: HirBlock::new(vec![guard, ret()], sp()),
            span: sp(),
            ..Default::default()
        });
        run(&mut program);
        assert_eq!(
            program.cold_if_arms.get(&cond_id),
            None,
            "a value return is not the function's fault path",
        );
    }

    /// The per-`if` walk descends into loop bodies, so a fault branch inside a
    /// loop is weighted like one outside it.
    #[test]
    fn test_run_fault_branch_inside_a_loop_is_weighted() {
        let looping = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: cond(),
                body: block(vec![if_stmt(block(vec![throw()]), None)]),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            sp(),
        );
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "scan".into(),
            body: HirBlock::new(vec![looping], sp()),
            span: sp(),
            ..Default::default()
        });
        run(&mut program);
        assert_eq!(
            program.cold_if_arms.get(&HirNodeId::new(0)),
            Some(&ColdArm::Then),
            "the throwing arm of a loop-nested if is cold",
        );
    }
}

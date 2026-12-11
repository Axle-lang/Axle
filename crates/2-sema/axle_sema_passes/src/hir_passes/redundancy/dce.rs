//! HIR Dead Code Elimination.
//!
//! Two narrow shapes are removed:
//!
//! 1. **Unused local with pure init.** A `let x : T = pure_expr;`
//!    whose `LocalId` is never read, written or captured anywhere in
//!    its block is dropped. "Pure" is the
//!    [`can_be_discarded`](HirExpr::can_be_discarded) predicate — literals, locals, params, `self`,
//!    and pure arith / bit / cmp trees over those leaves in which no
//!    division or overflowing `+ - *` can still trap (an unread `a / b` is
//!    the only place its zero-divisor abort is written). Anything reachable through
//!    `Call` / `Field` / `Index` / `HeapAlloc` / … is conservatively
//!    kept (the init may have allocated, written, or thrown).
//!
//! 2. **Pure expression-statement.** `pure_expr;` (an expression
//!    used purely for its value, then discarded) is dropped when
//!    `can_be_discarded` accepts it. `f();` is kept because the
//!    call is the side-effect.
//!
//! A local that is only written is kept: its assignment is not pure, and
//! it needs the declaration to write into.
//!
//! Transitive elimination (a `let x = …;` whose only read is
//! itself eliminated by step 1 / 2) is achieved by re-running the
//! pass to fixed point — see [`prune_to_fixpoint`] for the round
//! budget and which way exhausting it runs.

use std::collections::HashSet;

use axle_common::limits;
use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::{ArithOverflow, PlainOverflow};

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_block_mut, walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit, HirVisitMut,
};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let mut pruner = DcePruner;
    for f in program.iter_user_functions_mut() {
        pruner.visit_block(&mut f.body);
    }
    for l in &mut program.lambdas {
        pruner.visit_block(&mut l.body);
    }
}

struct DcePruner;

impl HirVisitMut for DcePruner {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Recurse first: pruning a nested block can drop the last read of an
        // outer local, so the top-level liveness scan below must run on the
        // already-pruned inner blocks. The canonical descent also reaches
        // block-expressions (`let x = { … }`).
        walk_hir_block_mut(self, block);
        prune_to_fixpoint(block, limits::HIR_REWRITE_FIXPOINT_ROUNDS);
    }
}

/// Drop this block's dead statements until a round removes none, or
/// `max_rounds` elapse. The round is re-run because a `retain` that drops a
/// binding can kill a later one (transitive death), and the statement count is
/// the state the kernel engine tests for stability.
///
/// Returns whether the fixpoint was reached.
///
/// **A capped run is kept, not discarded**: each removal is justified by the
/// liveness of the statements as they stood, so the truncation only leaves dead
/// code standing — it costs an optimisation and cannot remove a live binding.
/// That is the opposite direction from a proof fixpoint, whose capped state
/// must be thrown away (see [`limits::HIR_REWRITE_FIXPOINT_ROUNDS`]).
fn prune_to_fixpoint(block: &mut HirBlock, max_rounds: u32) -> bool {
    let stmt_count = block.stmts.len();
    iterate_to_fixpoint(stmt_count, max_rounds, |_| {
        let live = LiveLocals::of(block);
        block.stmts.retain(|s| !live.leaves_dead(s));
        block.stmts.len()
    })
    .converged
}

/// The locals a block reads, writes or captures — the ones a `VariableDecl`
/// must not be dropped for.
struct LiveLocals {
    locals: HashSet<LocalId>,
}

impl LiveLocals {
    fn of(block: &HirBlock) -> Self {
        let mut live = Self {
            locals: HashSet::new(),
        };
        live.visit_block(block);
        live
    }

    /// Whether `stmt` binds an unused local to a pure value, or computes a pure
    /// value only to discard it.
    fn leaves_dead(&self, stmt: &HirStmt) -> bool {
        self.leaves_dead_under(stmt, ArithOverflow::PLAIN_OPERATOR)
    }

    /// [`Self::leaves_dead`] under an explicit overflow `policy`, so each
    /// policy's answer can be asked whatever the language chose.
    fn leaves_dead_under(&self, stmt: &HirStmt, policy: PlainOverflow) -> bool {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            let init_pure = d
                .init
                .as_ref()
                .is_none_or(|init| init.can_be_discarded_under(policy));
            return init_pure && !self.locals.contains(&d.local);
        }
        if let HirStmtKind::Expression(e) = &stmt.kind {
            return e.can_be_discarded_under(policy);
        }
        false
    }
}

impl HirVisit for LiveLocals {
    /// A teardown statement names its binding by `LocalId`, not through an
    /// expression, so the canonical descent never reports it as a read. Dropping
    /// the `VariableDecl` under it leaves the release reading an unbound local.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::DropEnumPayload { local, .. }
        | HirStmtKind::DropClosureEnv {
            env_local: local, ..
        } = &stmt.kind
        {
            self.locals.insert(*local);
        }
        walk_hir_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = &expr.kind {
            self.locals.insert(*id);
        }
        walk_hir_expr(self, expr);
    }
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // A write target keeps its root local alive: dropping the
        // `VariableDecl` while an assignment to the same local survives leaves
        // codegen with an unbound local. A bare `Local` target is the root;
        // `Field` / `Index` / `Deref` reach it through a receiver the canonical
        // descent visits as a `Local(_)` read.
        if let HirLValue::Local(id) = lvalue {
            self.locals.insert(*id);
        }
        walk_hir_lvalue(self, lvalue);
    }
    fn visit_capture_source(&mut self, source: &CaptureSource) {
        // A closure reads its captured source in the creating frame, so that
        // local must stay bound.
        if let CaptureSource::Local(id) = source {
            self.locals.insert(*id);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::ops::{ArithOp, CmpOp};
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::tables::builtins;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{ArithFit, ArithOverflow, OverflowSafety};

    use axle_hir::expr::{
        CallEffect, HirArithBinary, HirAssignExpr, HirCallExpr, HirCallTarget, HirCmpBinary,
    };
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirIfStmt, HirVariableDecl};

    use super::*;
    use crate::tests::{analyze_code, analyze_code_without_transforms, user_fn};
    use crate::Transform;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn decl_stmt(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: "x".into(),
                ty: HirType::I32,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn assign_stmt(id: u32, value: HirExpr) -> HirStmt {
        let assign = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    #[test]
    fn test_dce_keeps_decl_when_local_only_written() {
        // `let x = 5; x = 7;` — `x` is never read, only written. The
        // assignment survives (it is not a pure leaf), so the decl that
        // binds the slot it writes must survive too; otherwise codegen
        // faces an unbound local.
        let body = HirBlock::new(vec![decl_stmt(1, int(5)), assign_stmt(1, int(7))], sp());
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        assert_eq!(
            prog.functions[0].body.stmts.len(),
            2,
            "decl backing a written local must not be eliminated"
        );
    }

    #[test]
    fn test_dce_drops_decl_when_local_never_used() {
        // `let x = 5;` with no read and no write — pure init, dead.
        let body = HirBlock::new(vec![decl_stmt(1, int(5))], sp());
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        assert_eq!(
            prog.functions[0].body.stmts.len(),
            0,
            "pure unused decl should be eliminated"
        );
    }

    #[test]
    fn test_dce_keeps_decl_read_only_by_an_enum_payload_drop() {
        // `let b = a; drop_enum(b);` — the teardown names `b` by id, so the
        // decl must outlive it even though `a` is a pure init.
        let drop = HirStmt::new(
            HirStmtKind::DropEnumPayload {
                local: LocalId::new(2),
                enum_ty: TypeId::new(1),
            },
            sp(),
        );
        let body = HirBlock::new(
            vec![decl_stmt(1, int(5)), decl_stmt(2, local_read(1)), drop],
            sp(),
        );
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        assert_eq!(prog.functions[0].body.stmts.len(), 3);
    }

    fn local_read(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `let a = 5; let b = a;` — `b` dies on the first round, which is what
    /// makes `a` dead on the second. Two removals plus the confirmation round
    /// is exactly the transitive shape the budget is sized for.
    fn transitive_chain() -> HirBlock {
        HirBlock::new(
            vec![decl_stmt(1, int(5)), decl_stmt(2, local_read(1))],
            sp(),
        )
    }

    #[test]
    fn test_prune_to_fixpoint_converges_and_removes_the_transitive_chain() {
        let mut block = transitive_chain();
        assert!(
            prune_to_fixpoint(&mut block, limits::HIR_REWRITE_FIXPOINT_ROUNDS),
            "a two-link chain settles within the budget"
        );
        assert!(block.stmts.is_empty());
    }

    #[test]
    fn test_prune_to_fixpoint_capped_leaves_the_surviving_binding_standing() {
        // One round only: `b` goes, `a` does not. The capped run reports it,
        // and what it left behind is *more* code, never a removed live one.
        let mut block = transitive_chain();
        assert!(
            !prune_to_fixpoint(&mut block, 1),
            "one round cannot reach the fixpoint of a two-link chain"
        );
        assert_eq!(
            block.stmts.len(),
            1,
            "exhausting the budget leaves dead code standing, it does not remove live code"
        );
    }

    fn function_over(body: HirBlock) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        });
        prog
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(3),
            sp(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        )
    }

    fn less_than(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(4),
            sp(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op: CmpOp::Less,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
            }),
        )
    }

    fn expr_stmt(value: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(value), sp())
    }

    /// A call to the `abs` builtin over one local: effectful as far as the
    /// pass knows, so it is never a dead statement.
    fn builtin_call() -> HirExpr {
        let id = builtins::id_for(fn_name::ABS).expect("the abs builtin is registered");
        HirExpr::new(
            HirNodeId::new(5),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(id),
                args: vec![local_read(2)],
                callee_span: sp(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// `q / b` may trap on a zero divisor, so an unread quotient is not dead
    /// code: dropping its binding would drop the trap with it.
    #[test]
    fn test_dce_keeps_unused_decl_whose_init_divides() {
        let mut prog = function_over(HirBlock::new(
            vec![decl_stmt(
                1,
                arith(ArithOp::Div, local_read(2), local_read(3)),
            )],
            sp(),
        ));
        run(&mut prog);
        assert_eq!(
            prog.functions[0].body.stmts.len(),
            1,
            "a division may trap and must outlive its unread result"
        );
    }

    /// The same trap, reached through a bare expression statement.
    #[test]
    fn test_dce_keeps_expression_statement_that_divides() {
        let mut prog = function_over(HirBlock::new(
            vec![expr_stmt(arith(ArithOp::Div, local_read(2), local_read(3)))],
            sp(),
        ));
        run(&mut prog);
        assert_eq!(prog.functions[0].body.stmts.len(), 1, "`a / b;` may trap");
    }

    /// A remainder traps on a zero divisor exactly as a quotient does.
    #[test]
    fn test_dce_keeps_unused_decl_whose_init_takes_a_remainder() {
        let mut prog = function_over(HirBlock::new(
            vec![decl_stmt(
                1,
                arith(ArithOp::Mod, local_read(2), local_read(3)),
            )],
            sp(),
        ));
        run(&mut prog);
        assert_eq!(prog.functions[0].body.stmts.len(), 1, "`a % b` may trap");
    }

    /// `lhs <op> rhs` under the overflow verdict a test is about.
    fn arith_under(safety: OverflowSafety, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        let mut sum = arith(ArithOp::Add, lhs, rhs);
        if let HirExprKind::ArithBinary(b) = &mut sum.kind {
            b.exactness = safety;
        }
        sum
    }

    fn proven_to_fit() -> OverflowSafety {
        let mut safety = OverflowSafety::default();
        safety.set_fit(Stamped::new(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        safety
    }

    /// The control for the tests above: an unread sum that cannot trap is dead
    /// and goes, so their survival is the trap and not the shape.
    #[test]
    fn test_dce_drops_expression_statement_that_is_wrapping_arithmetic() {
        let mut prog = function_over(HirBlock::new(
            vec![expr_stmt(arith_under(
                OverflowSafety::of(ArithOverflow::Wrapping),
                local_read(2),
                int(1),
            ))],
            sp(),
        ));
        run(&mut prog);
        assert!(
            prog.functions[0].body.stmts.is_empty(),
            "a wrapping `a + 1;` has no effect"
        );
    }

    #[test]
    fn test_dce_drops_expression_statement_that_is_a_proven_sum() {
        let mut prog = function_over(HirBlock::new(
            vec![expr_stmt(arith_under(
                proven_to_fit(),
                local_read(2),
                int(1),
            ))],
            sp(),
        ));
        run(&mut prog);
        assert!(
            prog.functions[0].body.stmts.is_empty(),
            "a sum proven to fit cannot trap and has no effect"
        );
    }

    /// An exact sum no analysis proved to fit traps on overflow: removing it
    /// would remove that abort.
    #[test]
    #[ignore = "guards PlainOverflow::Traps; the plain operator wraps"]
    fn test_dce_keeps_expression_statement_that_is_an_unproven_sum() {
        let mut prog = function_over(HirBlock::new(
            vec![expr_stmt(arith_under(
                OverflowSafety::default(),
                local_read(2),
                int(1),
            ))],
            sp(),
        ));
        run(&mut prog);
        assert_eq!(prog.functions[0].body.stmts.len(), 1, "`a + 1;` may trap");
    }

    /// A call is the side effect, so the statement stays whatever its value.
    #[test]
    fn test_dce_keeps_expression_statement_that_calls() {
        let mut prog = function_over(HirBlock::new(vec![expr_stmt(builtin_call())], sp()));
        run(&mut prog);
        assert_eq!(prog.functions[0].body.stmts.len(), 1);
    }

    /// An `if` condition reads its locals, so the binding it tests is live.
    #[test]
    fn test_dce_keeps_decl_read_by_a_later_if_condition() {
        let guard = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: less_than(local_read(1), int(3)),
                then_block: HirBlock::new(Vec::new(), sp()),
                else_arm: None,
            }),
            sp(),
        );
        let mut prog = function_over(HirBlock::new(vec![decl_stmt(1, int(5)), guard], sp()));
        run(&mut prog);
        assert_eq!(
            prog.functions[0].body.stmts.len(),
            2,
            "the condition reads `x`"
        );
    }

    /// A `return` reads its value, so the binding feeding it is live.
    #[test]
    fn test_dce_keeps_decl_read_by_a_return() {
        let ret = HirStmt::new(HirStmtKind::Return(Some(local_read(1))), sp());
        let mut prog = function_over(HirBlock::new(vec![decl_stmt(1, int(5)), ret], sp()));
        run(&mut prog);
        assert_eq!(
            prog.functions[0].body.stmts.len(),
            2,
            "the return reads `x`"
        );
    }

    /// Dead code inside a branch is removed too: the walk reaches nested
    /// blocks, and the guard that owns them stays because it reads a local.
    #[test]
    fn test_dce_removes_unused_pure_decl_nested_in_a_branch() {
        let guard = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: less_than(int(1), int(3)),
                then_block: HirBlock::new(vec![decl_stmt(2, int(9))], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let mut prog = function_over(HirBlock::new(vec![guard], sp()));
        run(&mut prog);
        let HirStmtKind::If(kept) = &prog.functions[0].body.stmts[0].kind else {
            panic!("the guard itself is live");
        };
        assert!(
            kept.then_block.stmts.is_empty(),
            "the unread `x` inside the branch is dead"
        );
    }

    /// A second run over a settled block keeps a live write: the binding it
    /// assigns to is not reclaimed by repetition.
    #[test]
    fn test_dce_second_run_keeps_a_decl_backing_a_write() {
        let mut prog = function_over(HirBlock::new(
            vec![decl_stmt(1, int(5)), assign_stmt(1, int(7))],
            sp(),
        ));
        run(&mut prog);
        run(&mut prog);
        assert_eq!(
            prog.functions[0].body.stmts.len(),
            2,
            "the write keeps `x` alive"
        );
    }

    /// The names of the `let`s `function` declares at its top level.
    fn decl_names(program: &HirProgram, function: &str) -> Vec<String> {
        user_fn(program, function)
            .body
            .stmts
            .iter()
            .filter_map(|s| {
                if let HirStmtKind::VariableDecl(vd) = &s.kind {
                    return Some(vd.name.clone());
                }
                None
            })
            .collect()
    }

    /// The same shape as the unit tests, through the front end: an unread
    /// `let` that cannot trap is removed from a real function.
    #[test]
    fn test_dce_front_end_drops_unused_pure_local() {
        let src = "fn f(a : i32) : i32 {
    let unused : i32 = a + 1;
    return a;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert!(
            !decl_names(&program, "f")
                .iter()
                .any(|n| n.as_str() == "unused"),
            "an unread pure local is dead"
        );
    }

    /// A call initialiser is not pure, so its unread binding stays. Inlining is
    /// off because an inlined `g(a)` is the pure `a` and would be dead.
    #[test]
    fn test_dce_front_end_keeps_unused_local_initialised_by_a_call() {
        let src = "fn g(x : i32) : i32 {
    return x;
}
fn f(a : i32) : i32 {
    let unused : i32 = g(a);
    return a;
}
";
        let program = analyze_code_without_transforms(src, &[Transform::InlineTrivial])
            .expect("the fixture compiles");
        assert!(
            decl_names(&program, "f")
                .iter()
                .any(|n| n.as_str() == "unused"),
            "a call may have effects, so its binding is kept"
        );
    }

    /// While the plain operator wraps, an unread plain `a + b` cannot trap and
    /// is removed like an unread `wrappingAdd`.
    #[test]
    fn test_dce_front_end_drops_unused_local_of_a_plain_sum_while_the_plain_operator_wraps() {
        let src = "fn f(a : i32, b : i32) : i32 {
    let s : i32 = a + b;
    return a;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert!(
            !decl_names(&program, "f").iter().any(|n| n.as_str() == "s"),
            "a wrapping sum has no effect, so its binding is dead"
        );
    }

    /// An unread binding of an unproven plain sum: dead only under the policy
    /// where the plain operator wraps. Both policies are asked directly.
    #[test]
    fn test_dce_unread_unproven_sum_follows_the_overflow_policy() {
        let block = HirBlock::new(
            vec![decl_stmt(
                1,
                arith(ArithOp::Add, local_read(2), local_read(3)),
            )],
            sp(),
        );
        let live = LiveLocals::of(&block);
        let decl = &block.stmts[0];
        assert!(live.leaves_dead_under(decl, PlainOverflow::Wraps));
        assert!(!live.leaves_dead_under(decl, PlainOverflow::Traps));
        assert_eq!(
            live.leaves_dead(decl),
            ArithOverflow::PLAIN_OPERATOR == PlainOverflow::Wraps
        );
    }

    /// The division trap, end to end: the unread quotient keeps its binding.
    #[test]
    fn test_dce_front_end_keeps_unused_division_local() {
        let src = "fn f(a : i32, b : i32) : i32 {
    let q : i32 = a / b;
    return a;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert!(
            decl_names(&program, "f").iter().any(|n| n.as_str() == "q"),
            "a division may trap, so its binding is kept"
        );
    }

    /// A chain of unread pure locals settles to nothing: removing the last
    /// reader makes the one before it dead.
    #[test]
    fn test_dce_front_end_removes_an_unread_chain_of_pure_locals() {
        let src = "fn f(a : i32) : i32 {
    let t : i32 = a + 1;
    let u : i32 = t * 2;
    return a;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert!(
            decl_names(&program, "f").is_empty(),
            "both bindings are dead"
        );
    }
}

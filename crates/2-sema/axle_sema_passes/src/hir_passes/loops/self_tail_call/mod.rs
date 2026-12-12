//! Self-tail-recursion → loop (TRE).
//!
//! A directly self-recursive **tail** call becomes an in-place loop, so a recursion O(depth)
//! in stack frames becomes O(1). Each parameter is read through a mutable shadow local
//! seeded once at entry, and the body is wrapped in `while(true)`:
//!
//! ```text
//! let tre.n = n; let tre.acc = acc;
//! while (true) {
//!     if (tre.n <= 1) { return tre.acc; }
//!     let t0 = tre.n - 1; let t1 = tre.acc * tre.n;
//!     tre.n = t0; tre.acc = t1; continue;
//! }
//! ```
//!
//! The two-phase (temps-then-commit) update is the soundness crux:
//! interdependent arguments like `fact(n-1, acc*n)` must read the *old*
//! shadows before either is overwritten.
//!
//! Entry: the post-check HIR, after `drop_insertion` and `inline_trivial`.
//! Exit: the wrapped body, each rewritable tail self-return rewritten into a
//! simultaneous parameter update + `continue`. [`eligibility`] holds the
//! gates, [`transform`] decides per function, [`rewrite`] rewrites the body with
//! nodes tagged `SyntheticReason::TailCallElim`, [`journal`] books each site it touched.
//!
//! # Eligibility
//!
//! The kind is `Free` or `StaticMethod` (no implicit `self`); the body has no
//! tail-expression result; at least one *rewritable* tail self-return exists;
//! and every parameter is shadowable — reassigning its shadow each iteration
//! must be a plain value copy.
//!
//! That gate reads the **ownership**, not the type: a class-typed parameter is
//! spelled `HeapOwned(User(..))` whether it is borrowed or owned, so a
//! non-owning one qualifies, while an `own` parameter is refused because
//! overwriting its shadow would leak.
//!
//! The body must terminate on every path, so `while(true)` can only leave via
//! `return`.
//!
//! A tail self-return is rewritable only at the function top level or inside
//! `if` branches — never inside an inner loop (a `continue` would target the
//! wrong loop) nor inside `try` / `synchronized` / `defer` (turning `return`
//! into `continue` would skip finalisation).
//!
//! # Placement
//!
//! Runs after `inline_trivial` (post-inline shape) and before `slot_class`
//! (the reassigned shadow locals stay `Alloca`).
//!
//! Owned body locals keep their lifetimes: `drop_insertion` already stamped the
//! scope-exit drop ahead of the tail `return`, and the rewrite re-emits those
//! drops verbatim before the `continue`.
//!
//! Disabled on the LSP path: replacing parameter reads with shadow
//! locals is what the span index would lose.

mod eligibility;
mod journal;
mod rewrite;
mod transform;

use axle_hir::program::HirProgram;

/// Rewrite every eligible self-tail-recursive function into a loop.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        transform::try_rewrite_function(f, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{ArenaId, FunctionId, HirNodeId, ParamId, TypeId};
    use axle_hir_core::ops::{ArithOp, CmpOp};
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::{
        HirArithBinary, HirCallExpr, HirCallTarget, HirCmpBinary, HirExpr, HirExprKind,
    };
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirWhileStmt};

    use super::run;

    fn param(id: u32, name: &str) -> HirParameter {
        HirParameter {
            id: ParamId::new(id),
            name: name.to_string(),
            ty: HirType::I32,
            ..HirParameter::default()
        }
    }

    fn param_ref(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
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

    /// `fn fact(n, acc) { if (n <= 1) { return acc; } return fact(n-1, acc*n); }`
    fn fact() -> HirFunction {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op: CmpOp::LessEq,
                lhs: Box::new(param_ref(0)),
                rhs: Box::new(int(1)),
                unified_ty: HirType::I32,
            }),
        );
        let base = HirStmt::new(HirStmtKind::Return(Some(param_ref(1))), Span::new(0, 1));
        let guard = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![base], Span::new(0, 1)),
                else_arm: None,
            }),
            Span::new(0, 1),
        );
        let tail = HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::I32,
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(FunctionId::new(0)),
                    args: vec![
                        arith(ArithOp::Sub, param_ref(0), int(1)),
                        arith(ArithOp::Mul, param_ref(1), param_ref(0)),
                    ],
                    callee_span: Span::new(0, 1),
                    effect: Default::default(),
                }),
            ))),
            Span::new(0, 1),
        );
        HirFunction {
            id: FunctionId::new(0),
            name: "fact".into(),
            params: vec![param(0, "n"), param(1, "acc")],
            return_type: HirType::I32,
            body: HirBlock::new(vec![guard, tail], Span::new(0, 1)),
            ..Default::default()
        }
    }

    #[test]
    fn test_tre_fact_is_rewritten_to_while_loop() {
        let mut p = HirProgram::new();
        p.push_function(fact());
        run(&mut p);
        let body = &p.functions[0].body;
        // Two seed decls (n, acc) then the while(true).
        assert_eq!(body.stmts.len(), 3, "seeds + while, got {:#?}", body.stmts);
        assert!(matches!(body.stmts[0].kind, HirStmtKind::VariableDecl(_)));
        assert!(matches!(body.stmts[1].kind, HirStmtKind::VariableDecl(_)));
        assert!(matches!(body.stmts[2].kind, HirStmtKind::While(_)));
    }

    #[test]
    fn test_tre_loop_body_ends_in_continue_no_self_call() {
        let mut p = HirProgram::new();
        p.push_function(fact());
        run(&mut p);
        let HirStmtKind::While(w) = &p.functions[0].body.stmts[2].kind else {
            panic!("expected while");
        };
        // The tail return became `let t0=…; let t1=…; s0=t0; s1=t1; continue`.
        let last = w.body.stmts.last().expect("non-empty loop body");
        assert!(matches!(last.kind, HirStmtKind::Continue));
    }

    /// An `own` parameter is the callee's to release; overwriting its
    /// shadow once per iteration would leak the referent.
    #[test]
    fn test_tre_skips_owned_pointer_params() {
        for ty in [
            HirType::String,
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::HeapShared(Box::new(HirType::I32)),
            HirType::HeapWeak(Box::new(HirType::I32)),
        ] {
            let mut f = fact();
            f.params[0].ty = ty.clone();
            f.params[0].ownership = OwnershipKind::Owned;
            let mut p = HirProgram::new();
            p.push_function(f);
            run(&mut p);
            assert!(
                matches!(
                    p.functions[0].body.stmts.last().map(|s| &s.kind),
                    Some(HirStmtKind::Return(_))
                ),
                "an owned {ty:?} must not be shadowed"
            );
        }
    }

    /// A borrowed or `mut` pointer parameter is a raw address the callee
    /// never releases, so reassigning its shadow copies a pointer and
    /// nothing else. A class-typed parameter is spelled `HeapOwned(User)`
    /// regardless of ownership, which is why the gate reads `ownership`
    /// and not the type — the borrowed tree / list walk is the shape this
    /// unlocks.
    #[test]
    fn test_tre_accepts_non_owning_pointer_params() {
        for ownership in [OwnershipKind::Borrowed, OwnershipKind::Mutable] {
            for ty in [
                HirType::HeapOwned(Box::new(HirType::I32)),
                HirType::Borrow(Box::new(HirType::I32)),
                HirType::Ptr(Some(Box::new(HirType::I32))),
                HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
            ] {
                let mut f = fact();
                f.params[0].ty = ty.clone();
                f.params[0].ownership = ownership;
                let mut p = HirProgram::new();
                p.push_function(f);
                run(&mut p);
                assert!(
                    matches!(
                        p.functions[0].body.stmts.last().map(|s| &s.kind),
                        Some(HirStmtKind::While(_))
                    ),
                    "a {ownership:?} {ty:?} carries no release and must be shadowable"
                );
            }
        }
    }

    /// `fn fact(n, acc) { if (n <= 1) { return acc; } fact(n-1, acc*n) }` —
    /// the tail value is a final expression (`body.result`), NOT an explicit
    /// `return`. The normalisation step moves it into a trailing `return`, so
    /// the self-tail recursion is still detected and rewritten into the loop.
    #[test]
    fn test_tre_tail_expression_body_is_rewritten_to_while_loop() {
        let mut f = fact();
        // Turn the trailing `return fact(n-1, acc*n);` statement into a
        // final-expression `body.result` (drop the explicit `return`).
        let tail = f.body.stmts.pop().expect("fact has a trailing return");
        let HirStmtKind::Return(Some(call)) = tail.kind else {
            panic!("fact's trailing statement is a Return(Some(_))");
        };
        f.body = HirBlock::with_result(f.body.stmts.clone(), call, f.body.span);
        assert!(
            f.body.result.is_some(),
            "fixture must have a final-expression tail"
        );

        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);

        let body = &p.functions[0].body;
        assert_eq!(
            body.stmts.len(),
            3,
            "seeds + while expected, got {:#?}",
            body.stmts
        );
        assert!(
            body.result.is_none(),
            "the tail expression must have been normalised away"
        );
        assert!(matches!(body.stmts[2].kind, HirStmtKind::While(_)));
        let HirStmtKind::While(w) = &body.stmts[2].kind else {
            panic!("expected while after seeds");
        };
        assert!(matches!(
            w.body.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::Continue)
        ));
    }

    #[test]
    fn test_tre_skips_non_self_recursive() {
        let mut f = fact();
        // Point the tail call at a different function id.
        if let HirStmtKind::Return(Some(e)) = &mut f.body.stmts[1].kind {
            if let HirExprKind::Call(c) = &mut e.kind {
                c.target = HirCallTarget::Function(FunctionId::new(99));
            }
        }
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        assert!(matches!(
            p.functions[0].body.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::Return(_))
        ));
    }

    fn self_call(arity_args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: arity_args,
                callee_span: Span::new(0, 1),
                effect: Default::default(),
            }),
        )
    }

    /// A self-tail-return nested inside a `while` loop must NOT be
    /// rewritten: its `continue` would target the inner loop, not the
    /// synthesised TRE loop, changing control flow. `TailSelfCalls`
    /// only descends into top-level / `if` sites, so the function has zero
    /// rewritable returns and is left untouched.
    #[test]
    fn test_tre_does_not_rewrite_self_call_inside_while() {
        // `fn fact(n, acc) { while (n<=1) { return fact(n-1, acc); } return acc; }`
        let inner_return = HirStmt::new(
            HirStmtKind::Return(Some(self_call(vec![
                arith(ArithOp::Sub, param_ref(0), int(1)),
                param_ref(1),
            ]))),
            Span::new(0, 1),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    Span::new(0, 1),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                body: HirBlock::new(vec![inner_return], Span::new(0, 1)),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::new(0, 1),
        );
        let base = HirStmt::new(HirStmtKind::Return(Some(param_ref(1))), Span::new(0, 1));
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "fact".into(),
            params: vec![param(0, "n"), param(1, "acc")],
            return_type: HirType::I32,
            body: HirBlock::new(vec![while_stmt, base], Span::new(0, 1)),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        // No rewritable site (the only self-call is under `while`) → the
        // body keeps its original shape: a `While` then a `Return`, with
        // no TRE seed decls prepended.
        let stmts = &p.functions[0].body.stmts;
        assert_eq!(stmts.len(), 2, "body must be unchanged, got {stmts:#?}");
        assert!(matches!(stmts[0].kind, HirStmtKind::While(_)));
        assert!(matches!(stmts[1].kind, HirStmtKind::Return(_)));
    }

    /// `fn swap(a, b) { if (a==b) return a; return swap(b, a); }` — the
    /// simultaneous update must read the *old* shadow values: the rewrite
    /// evaluates each new argument into a temp before any commit, so
    /// `a' = b; b' = a` does not clobber `a` before `b'` reads it. The loop
    /// body must contain two `VariableDecl` temps before the two shadow
    /// assigns.
    #[test]
    fn test_tre_simultaneous_update_swap() {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op: CmpOp::Eq,
                lhs: Box::new(param_ref(0)),
                rhs: Box::new(param_ref(1)),
                unified_ty: HirType::I32,
            }),
        );
        let base = HirStmt::new(HirStmtKind::Return(Some(param_ref(0))), Span::new(0, 1));
        let guard = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(vec![base], Span::new(0, 1)),
                else_arm: None,
            }),
            Span::new(0, 1),
        );
        // `return swap(b, a);` — arguments swapped.
        let tail = HirStmt::new(
            HirStmtKind::Return(Some(self_call(vec![param_ref(1), param_ref(0)]))),
            Span::new(0, 1),
        );
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "swap".into(),
            params: vec![param(0, "a"), param(1, "b")],
            return_type: HirType::I32,
            body: HirBlock::new(vec![guard, tail], Span::new(0, 1)),
            ..Default::default()
        };
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        let HirStmtKind::While(w) = &p.functions[0].body.stmts[2].kind else {
            panic!("expected while after seeds");
        };
        // The tail expanded to: let t0=b; let t1=a; s0=t0; s1=t1; continue.
        // Two temp decls must precede the two shadow assigns so both reads
        // happen before any write (simultaneity).
        let decls = w
            .body
            .stmts
            .iter()
            .filter(|s| matches!(s.kind, HirStmtKind::VariableDecl(_)))
            .count();
        assert_eq!(
            decls, 2,
            "both new arguments must be staged into temps before committing"
        );
        let first_assign = w.body.stmts.iter().position(|s| {
            matches!(&s.kind, HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::Assign(_)))
        });
        let last_decl = w
            .body
            .stmts
            .iter()
            .rposition(|s| matches!(s.kind, HirStmtKind::VariableDecl(_)));
        assert!(
            matches!((last_decl, first_assign), (Some(d), Some(a)) if d < a),
            "every temp decl must precede the first shadow commit"
        );
        assert!(matches!(
            w.body.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::Continue)
        ));
    }

    // ── what a reader is told ───────────────────────────────────────────────
    //
    // `Subject::TailCall` needs a producer: without one, asking why a recursion
    // was not turned into a loop answers nothing — the same answer a satisfied
    // query gives.

    use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

    /// Run the pass over `f` under a recorder, and hand back the tail-call
    /// verdicts it filed.
    fn journal(f: HirFunction) -> Vec<Decision> {
        let mut p = HirProgram::new();
        p.push_function(f);
        let r = recorder().expect("a fresh thread is not recording");
        run(&mut p);
        r.take()
            .into_iter()
            .filter(|d| d.subject == Subject::TailCall)
            .collect()
    }

    /// A rewritten function says so, and names itself.
    #[test]
    fn test_journal_records_a_recursion_turned_into_a_loop() {
        let log = journal(fact());
        assert_eq!(log.len(), 1, "one verdict per recursive function");
        assert!(log[0].outcome.applied());
        assert!(
            log[0].detail.contains("fact"),
            "the function must be named: {:?}",
            log[0].detail
        );
    }

    /// **A function that never calls itself files nothing.** Every function in
    /// the program would otherwise report a refusal about a rewrite it never
    /// asked for.
    #[test]
    fn test_journal_is_silent_about_a_function_that_never_recurses() {
        let mut f = fact();
        if let HirStmtKind::Return(Some(e)) = &mut f.body.stmts[1].kind {
            if let HirExprKind::Call(c) = &mut e.kind {
                c.target = HirCallTarget::Function(FunctionId::new(99));
            }
        }
        assert!(journal(f).is_empty());
    }

    /// A self-call that is not in tail position is refused, and the answer says
    /// which premise is missing rather than that nothing happened.
    #[test]
    fn test_journal_names_a_recursion_that_is_not_in_tail_position() {
        let mut f = fact();
        // Wrap the tail call so the return value is computed *after* it: the
        // caller frame still has work to do, which is what makes it not a tail
        // call.
        if let HirStmtKind::Return(Some(e)) = &mut f.body.stmts[1].kind {
            let inner = e.clone();
            *e = HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::I32,
                HirExprKind::ArithBinary(HirArithBinary {
                    op: ArithOp::Add,
                    lhs: Box::new(inner),
                    rhs: Box::new(param_ref(0)),
                    unified_ty: HirType::I32,
                    signedness: Default::default(),
                    div: None,
                    exactness: Default::default(),
                }),
            );
        }
        let log = journal(f);
        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::RecursionNotInTailPosition)
        );
    }

    /// A parameter that takes ownership names itself in the answer, because
    /// that is the one word a reader would have to change.
    #[test]
    fn test_journal_names_the_parameter_that_owns_its_argument() {
        let mut f = fact();
        f.params[0].ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        f.params[0].ownership = OwnershipKind::Owned;
        let log = journal(f);
        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::ParameterOwnsItsArgument)
        );
        assert!(
            log[0].detail.contains('`'),
            "the parameter must be named: {:?}",
            log[0].detail
        );
    }

    /// Nothing is built when no one is recording.
    #[test]
    fn test_journal_costs_nothing_when_not_recording() {
        assert!(!axle_sema_decisions::recording());
        let mut p = HirProgram::new();
        p.push_function(fact());
        run(&mut p);
    }

    // ── declines: a self-call that is not a loop-safe tail call ─────────────

    /// Whether any expression under `block` names a parameter.
    fn reads_a_param(block: &HirBlock) -> bool {
        use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
        struct Scan {
            found: bool,
        }
        impl HirVisit for Scan {
            fn visit_expr(&mut self, e: &HirExpr) {
                if matches!(e.kind, HirExprKind::Param(_)) {
                    self.found = true;
                }
                walk_hir_expr(self, e);
            }
        }
        let mut scan = Scan { found: false };
        walk_hir_block(&mut scan, block);
        scan.found
    }

    /// A self-call passing one argument to a two-parameter function is not a
    /// tail call of this function: `is_tail_self` compares arity. The `fact`
    /// twin shows the correct arity is rewritten.
    #[test]
    fn test_tre_arity_mismatch_self_call_keeps_its_recursion() {
        let mut twin = HirProgram::new();
        twin.push_function(fact());
        run(&mut twin);
        assert_eq!(
            twin.functions[0].body.stmts.len(),
            3,
            "the twin is rewritten"
        );

        let mut f = fact();
        if let HirStmtKind::Return(Some(e)) = &mut f.body.stmts[1].kind {
            if let HirExprKind::Call(c) = &mut e.kind {
                c.args.truncate(1);
            }
        }
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        let stmts = &p.functions[0].body.stmts;
        assert_eq!(stmts.len(), 2, "the body is left as it was, got {stmts:#?}");
        assert!(matches!(stmts[1].kind, HirStmtKind::Return(_)));
    }

    /// `return fact(n-1, acc*n) + 1;` — the call's value is still consumed after
    /// it returns, so the frame has work left and the call is not in tail
    /// position. The bare `return fact(..)` twin is rewritten.
    #[test]
    fn test_tre_self_call_whose_value_is_still_used_keeps_its_recursion() {
        let mut twin = HirProgram::new();
        twin.push_function(fact());
        run(&mut twin);
        assert_eq!(
            twin.functions[0].body.stmts.len(),
            3,
            "the twin is rewritten"
        );

        let mut f = fact();
        if let HirStmtKind::Return(Some(e)) = &mut f.body.stmts[1].kind {
            let call = e.clone();
            *e = arith(ArithOp::Add, call, int(1));
        }
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        let stmts = &p.functions[0].body.stmts;
        assert_eq!(stmts.len(), 2, "no loop was built, got {stmts:#?}");
        assert!(matches!(stmts[1].kind, HirStmtKind::Return(_)));
    }

    /// A tail self-return inside a nested block is not a loop site: the rewrite
    /// descends only through `if` branches, so the block would have no loop
    /// structure to continue. The body keeps its plain recursion.
    #[test]
    fn test_tre_self_call_inside_a_nested_block_keeps_its_recursion() {
        let mut f = fact();
        let tail = f.body.stmts.pop().expect("fact ends in its tail return");
        f.body.stmts.push(HirStmt::new(
            HirStmtKind::Block(HirBlock::new(vec![tail], Span::new(0, 1))),
            Span::new(0, 1),
        ));
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        let stmts = &p.functions[0].body.stmts;
        assert_eq!(stmts.len(), 2, "the body is left as it was, got {stmts:#?}");
        assert!(matches!(stmts[1].kind, HirStmtKind::Block(_)));
    }

    /// The rewritten loop reads only its shadow locals. The seed declarations
    /// read each `Param` once by design, so the check looks inside the `while`
    /// alone: a surviving `Param` there would see the entry value on every
    /// iteration instead of the updated one.
    #[test]
    fn test_tre_rewritten_loop_reads_only_the_shadows() {
        let f = fact();
        assert!(
            reads_a_param(&f.body),
            "the fixture reads its parameters before the rewrite"
        );
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        let HirStmtKind::While(w) = &p.functions[0].body.stmts[2].kind else {
            panic!("expected while after seeds");
        };
        assert!(
            !reads_a_param(&w.body),
            "a parameter read survived the rewrite"
        );
    }

    /// Running the pass on its own output changes nothing: the self-call became
    /// `continue`, so no tail site is left to rewrite.
    #[test]
    fn test_tre_second_run_leaves_the_loop_unchanged() {
        let mut p = HirProgram::new();
        p.push_function(fact());
        run(&mut p);
        let once = p.functions[0].body.stmts.len();
        run(&mut p);
        let twice = &p.functions[0].body.stmts;
        assert_eq!(twice.len(), once, "a second pass wrapped again: {twice:#?}");
        assert!(matches!(
            twice.last().map(|s| &s.kind),
            Some(HirStmtKind::While(_))
        ));
    }
}

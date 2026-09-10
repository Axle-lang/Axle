//! Signed div/mod UB-guard elision analysis — populate
//! `HirProgram::div_guard_safe` with the `ArithBinary` `Div` / `Mod`
//! nodes whose divisor is provably `>= 1`, and write the same answer as
//! `DivGuard::ProvenPositiveDivisor` on each of those nodes.
//!
//! A positive divisor makes BOTH failing shapes of the signed guard
//! impossible at once: `divisor == 0` (the divide-by-zero trap) and
//! `divisor == -1 && dividend == INT_MIN` (the `sdiv` overflow trap).
//! So when the divisor is proven `>= 1` the whole guard is dead and
//! codegen (`ops::arith`) drops it — the `idiv`'s panic edge no longer
//! sits on the loop's critical path, unblocking LLVM loop scheduling.
//!
//! # Proof rule (sound, intentionally narrow)
//!
//! The divisor of a signed `Div` / `Mod` is accepted as `>= 1` only when
//! it is a **positive integer literal** (`>= 1`). That is the sole shape
//! whose value is fixed at compile time and cannot wrap.
//!
//! A *variable* divisor proven `>= 1` by arithmetic reasoning is NOT
//! accepted here: Axle integers wrap in two's complement, so a "monotone"
//! local (`let d = 1; d += C`) can wrap past `INT_MAX` back to `0` / `-1`,
//! at which point the elided guard would have been the only thing standing
//! between the program and a `SIGFPE` / an `INT_MIN / -1` overflow. Proving
//! a *variable* divisor positive soundly requires the two's-complement-aware
//! value-range analysis (`hir_analyses::range`), which bounds the divisor's
//! interval within its type; wiring that into this stamp is the sound way to
//! recover the variable-divisor case and is tracked in the roadmap.
//!
//! Absence of proof keeps the guard: an un-run pass leaves the set empty
//! and every guard is emitted, which is correct (just unoptimised). Note a
//! literal divisor is usually strength-reduced to a magic multiply by
//! `codegen::ops::const_div` (no guard at all), so this stamp is the
//! belt-and-braces path for the residual literal `idiv` sites.

use std::collections::HashSet;

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::Reason;
use axle_hir::{ArithOp, HirExpr, HirExprKind, HirNodeId, HirProgram};

/// Entry point — stamp `program.div_guard_safe` and each node's own
/// `DivGuard` for every function. Idempotent: both are rebuilt from scratch
/// each run, which is why the node write is an assignment
/// ([`super::div_facts::stamp_proven_positive`]) and not a refinement.
pub(crate) fn compute(program: &mut HirProgram) {
    let mut safe: HashSet<HirNodeId> = HashSet::new();
    for f in program.iter_user_functions() {
        let mut stamper = DivGuardStamper { safe: &mut safe };
        stamper.visit_block(&f.body);
    }
    super::div_facts::stamp_proven_positive(program, &safe);
    program.div_guard_safe = safe;
}

/// Stamp every signed `Div` / `Mod` node whose divisor is a positive
/// integer literal.
/// File this pass's verdict for one division.
///
/// A local helper rather than a `Decision` literal inside the walk: the record
/// is the same shape every time, and the interesting part — which of the two
/// premises was missing — reads better as one line beside the stamp it mirrors.
fn note(node: HirNodeId, safe: bool, literal: Option<i128>) {
    record(move || Decision {
        pass: "div_guard",
        function: None,
        node: Some(node),
        subject: Subject::DivGuard,
        outcome: if safe {
            Outcome::Applied(Reason::ProvenPositiveDivisorRange)
        } else if literal.is_none() {
            Outcome::Declined(Blocker::DivisorNotLiteral)
        } else {
            Outcome::Declined(Blocker::DivisorNotProvenPositive)
        },
        detail: match literal {
            Some(n) => format!("divisor literal {n}"),
            None => "divisor is not a literal".to_string(),
        },
    });
}

struct DivGuardStamper<'a> {
    safe: &'a mut HashSet<HirNodeId>,
}

impl HirVisit for DivGuardStamper<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::ArithBinary(a) = &expr.kind {
            // The signed UB guard only fires on integer `Div` / `Mod`, so
            // gate the stamp on the same shape; `expr.ty` is the result
            // type (every Axle scalar integer is signed today).
            if matches!(a.op, ArithOp::Div | ArithOp::Mod) && expr.ty.is_integer() {
                let literal = a.rhs.as_int_literal();
                let safe = literal.is_some_and(|n| n >= 1);
                if safe {
                    self.safe.insert(expr.id);
                }
                // Recorded on both paths. Until now a declined division left
                // nothing behind but the absence of its id from the set, so
                // "why is this division still guarded" could only be answered
                // by re-deriving this predicate by hand.
                note(expr.id, safe, literal);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        CompoundOp, HirArithBinary, HirBlock, HirCompoundExpr, HirExpr, HirFunction, HirLValue,
        HirNodeId, HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId, ScalarSignedness,
    };

    fn node(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
    }

    fn int_lit(id: u32, n: i128) -> HirExpr {
        node(id, HirType::I64, HirExprKind::IntLiteral(n))
    }

    fn div_mod(id: u32, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        arith_typed(id, op, HirType::I64, lhs, rhs)
    }

    /// An `ArithBinary` whose op and result type are both caller-chosen — the
    /// two conditions (`op` is `Div`/`Mod`, `expr.ty` is an integer) the stamp
    /// gates on besides the divisor literal.
    fn arith_typed(id: u32, op: ArithOp, ty: HirType, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            id,
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), Span::dummy())
    }

    /// `f(<arg>)` — a container the stamper must descend into to reach a
    /// nested `Div`/`Mod`.
    fn call_with_arg(id: u32, arg: HirExpr) -> HirExpr {
        node(
            id,
            HirType::I64,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: axle_hir::HirCallTarget::Function(axle_hir::FunctionId::new(0)),
                args: vec![arg],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn var_decl(local: u32, init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: "x".into(),
                ty: HirType::I64,
                init,
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    fn fn_with(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: "f".into(),
            return_type: HirType::I64,
            body: HirBlock::new(stmts, Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        }
    }

    fn run(f: HirFunction) -> HashSet<HirNodeId> {
        run_program(f).div_guard_safe.clone()
    }

    fn run_program(f: HirFunction) -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(f);
        compute(&mut p);
        p
    }

    /// Every `Div` / `Mod` node in the program, paired with the guard plan it
    /// carries — the node-side answer the table must agree with.
    fn div_guards(p: &HirProgram) -> Vec<(HirNodeId, axle_hir::DivGuard)> {
        struct C(Vec<(HirNodeId, axle_hir::DivGuard)>);
        impl HirVisit for C {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::ArithBinary(a) = &e.kind {
                    if matches!(a.op, ArithOp::Div | ArithOp::Mod) {
                        self.0.push((e.id, *a.div_facts().guard));
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut c = C(Vec::new());
        for f in &p.functions {
            c.visit_block(&f.body);
        }
        c.0
    }

    #[test]
    fn test_div_positive_literal_divisor_is_stamped() {
        let div = div_mod(10, ArithOp::Mod, int_lit(1, 100), int_lit(2, 7));
        let f = fn_with(vec![HirStmt::new(
            HirStmtKind::Return(Some(div)),
            Span::dummy(),
        )]);
        assert!(run(f).contains(&HirNodeId::new(10)));
    }

    #[test]
    fn test_div_zero_literal_divisor_is_not_stamped() {
        // A literal `0` divisor is not `>= 1`; the guard must survive.
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 0));
        let f = fn_with(vec![HirStmt::new(
            HirStmtKind::Return(Some(div)),
            Span::dummy(),
        )]);
        assert!(run(f).is_empty());
    }

    #[test]
    fn test_div_negative_literal_divisor_is_not_stamped() {
        // A literal `-1` divisor keeps the guard: `INT_MIN / -1` overflows.
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, -1));
        let f = fn_with(vec![HirStmt::new(
            HirStmtKind::Return(Some(div)),
            Span::dummy(),
        )]);
        assert!(run(f).is_empty());
    }

    #[test]
    fn test_div_monotone_local_divisor_is_not_stamped() {
        // let d = 2; d += 3; return n % d;
        // A *variable* divisor is refused even though `d` looks monotone:
        // `d += C` wraps in two's complement, so `d >= 1` is not sound. The
        // guard survives (this is the fix for the div-guard soundness hole).
        let decl = var_decl(0, Some(int_lit(1, 2)));
        let compound = node(
            20,
            HirType::Unit,
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(int_lit(21, 3)),
            }),
        );
        let div = div_mod(
            10,
            ArithOp::Mod,
            int_lit(2, 100),
            node(3, HirType::I64, HirExprKind::Local(LocalId::new(0))),
        );
        let f = fn_with(vec![
            decl,
            HirStmt::new(HirStmtKind::Expression(compound), Span::dummy()),
            HirStmt::new(HirStmtKind::Return(Some(div)), Span::dummy()),
        ]);
        assert!(run(f).is_empty());
    }

    /// The exact frontier of the `>= 1` proof rule: `1` is the smallest
    /// divisor for which BOTH failing shapes (`d == 0`, `d == -1 &&
    /// n == INT_MIN`) are impossible, so it must stamp. A rule tightened to
    /// `> 1` would silently keep a dead guard on every `/ 1`.
    #[test]
    fn test_div_guard_divisor_literal_one_is_stamped() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 1));
        assert!(run(fn_with(vec![ret(div)])).contains(&HirNodeId::new(10)));
    }

    /// The `Div` half of the op gate — the existing positive-literal proof
    /// runs through `Mod`, so without this a `Div`-only regression would go
    /// unseen.
    #[test]
    fn test_div_guard_div_op_positive_literal_divisor_is_stamped() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 7));
        assert!(run(fn_with(vec![ret(div)])).contains(&HirNodeId::new(10)));
    }

    /// The zero frontier on the `Mod` side: `x % 0` traps exactly like
    /// `x / 0`, so the guard must survive there too.
    #[test]
    fn test_div_guard_mod_zero_literal_divisor_is_not_stamped() {
        let m = div_mod(10, ArithOp::Mod, int_lit(1, 100), int_lit(2, 0));
        assert!(run(fn_with(vec![ret(m)])).is_empty());
    }

    /// A negative divisor beyond `-1` still fails the `>= 1` rule. `-7`
    /// cannot itself overflow an `sdiv`, so this pins the rule to the stated
    /// `>= 1` proof rather than a narrower "not 0 and not -1" reading.
    #[test]
    fn test_div_guard_mod_negative_literal_divisor_is_not_stamped() {
        let m = div_mod(10, ArithOp::Mod, int_lit(1, 100), int_lit(2, -7));
        assert!(run(fn_with(vec![ret(m)])).is_empty());
    }

    /// A parameter divisor carries no compile-time value: it can be `0` or
    /// `-1` at any call, so the guard is the only thing standing between the
    /// program and a `SIGFPE`.
    #[test]
    fn test_div_guard_param_divisor_is_not_stamped() {
        let p = node(
            3,
            HirType::I64,
            HirExprKind::Param(axle_hir::ParamId::new(0)),
        );
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), p);
        assert!(run(fn_with(vec![ret(div)])).is_empty());
    }

    /// A call-returned divisor is opaque — same reasoning as a parameter.
    #[test]
    fn test_div_guard_call_divisor_is_not_stamped() {
        let d = call_with_arg(3, int_lit(4, 2));
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), d);
        assert!(run(fn_with(vec![ret(div)])).is_empty());
    }

    /// `n / (4 + 3)` is a constant to a human but an `ArithBinary` to the
    /// stamp: `as_int_literal` sees no literal, so the proof rule declines.
    /// The rule accepts the literal SHAPE, not a folded value — pinning that
    /// keeps the pass from being credited with a folding it does not do.
    #[test]
    fn test_div_guard_unfolded_constant_divisor_is_not_stamped() {
        let folded = arith_typed(6, ArithOp::Add, HirType::I64, int_lit(7, 4), int_lit(8, 3));
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), folded);
        assert!(run(fn_with(vec![ret(div)])).is_empty());
    }

    /// The result-type gate in isolation: an integer-literal divisor on a
    /// **float** division. The signed integer UB guard never fires there, so
    /// stamping the node would put a float `Div` in a set codegen reads to
    /// elide an integer guard.
    #[test]
    fn test_div_guard_float_result_type_is_not_stamped() {
        let div = arith_typed(
            10,
            ArithOp::Div,
            HirType::F64,
            int_lit(1, 100),
            int_lit(2, 7),
        );
        assert!(run(fn_with(vec![ret(div)])).is_empty());
    }

    /// The op gate in isolation: `n + 7` has a positive integer literal on
    /// the right but carries no divisor at all.
    #[test]
    fn test_div_guard_add_with_positive_literal_rhs_is_not_stamped() {
        let add = arith_typed(
            10,
            ArithOp::Add,
            HirType::I64,
            int_lit(1, 100),
            int_lit(2, 7),
        );
        assert!(run(fn_with(vec![ret(add)])).is_empty());
    }

    /// Same, for `Sub` — the two remaining `ArithOp`s must both fall through.
    #[test]
    fn test_div_guard_sub_with_positive_literal_rhs_is_not_stamped() {
        let sub = arith_typed(
            10,
            ArithOp::Sub,
            HirType::I64,
            int_lit(1, 100),
            int_lit(2, 7),
        );
        assert!(run(fn_with(vec![ret(sub)])).is_empty());
    }

    /// The stamper is a visitor, so a `Div` buried in a call argument must be
    /// reached — a top-level-only scan would leave most real divisions
    /// unstamped while still passing every straight-line test.
    #[test]
    fn test_div_guard_div_nested_in_call_argument_is_stamped() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 4));
        let call = call_with_arg(20, div);
        assert!(run(fn_with(vec![ret(call)])).contains(&HirNodeId::new(10)));
    }

    /// Sibling discrimination: the qualifying node is stamped and the
    /// non-qualifying one is not, in the SAME walk. An over-broad stamp that
    /// marked every `Div` would pass each single-node test above.
    #[test]
    fn test_div_guard_stamps_only_the_qualifying_sibling() {
        let good = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 4));
        let bad = div_mod(11, ArithOp::Div, int_lit(3, 100), int_lit(4, 0));
        let f = fn_with(vec![
            HirStmt::new(HirStmtKind::Expression(good), Span::dummy()),
            ret(bad),
        ]);
        let safe = run(f);
        assert!(safe.contains(&HirNodeId::new(10)));
        assert!(!safe.contains(&HirNodeId::new(11)));
    }

    /// `compute` walks `iter_user_functions`, which skips body-less `extern "C"` declarations. A
    /// native function has no Axle-authored body to optimise; pinning the skip
    /// keeps a future switch to `functions` from stamping ids that live in a
    /// declaration-only shell.
    #[test]
    fn test_div_guard_native_function_body_is_not_stamped() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 4));
        let mut f = fn_with(vec![ret(div)]);
        f.is_native = true;
        assert!(run(f).is_empty());
    }

    /// The guard the node carries and the guard the table implies must be the
    /// same statement about the same division — that equality is the whole
    /// licence for a reader to stop consulting the table. Checked on a body
    /// holding one qualifying and one non-qualifying division at once, so a
    /// writer that stamped every node would fail here.
    #[test]
    fn test_div_guard_node_plan_agrees_with_the_table_on_every_division() {
        let good = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 4));
        let bad = div_mod(11, ArithOp::Div, int_lit(3, 100), int_lit(4, 0));
        let p = run_program(fn_with(vec![
            HirStmt::new(HirStmtKind::Expression(good), Span::dummy()),
            ret(bad),
        ]));
        let seen = div_guards(&p);
        assert_eq!(seen.len(), 2, "both divisions are visited");
        for (id, guard) in seen {
            let expected = if p.div_guard_safe.contains(&id) {
                axle_hir::DivGuard::ProvenPositiveDivisor
            } else {
                axle_hir::DivGuard::Checked
            };
            assert_eq!(guard, expected, "node {id:?} disagrees with the table");
        }
    }

    /// A division the proof rule declines keeps the fully-guarded default,
    /// provenance included: an un-revisited plan must read as lowering's own,
    /// not as a proof `div_guard` never made.
    #[test]
    fn test_div_guard_unproven_divisor_keeps_the_conservative_default_stamp() {
        let p = node(
            3,
            HirType::I64,
            HirExprKind::Param(axle_hir::ParamId::new(0)),
        );
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), p);
        let prog = run_program(fn_with(vec![ret(div)]));
        assert!(prog.div_guard_safe.is_empty());
        assert_eq!(
            div_guards(&prog),
            vec![(HirNodeId::new(10), axle_hir::DivGuard::Checked)]
        );
    }

    /// The rebuild is authoritative on the node too: a plan left over from an
    /// earlier shape must not survive a run whose set no longer names it, or
    /// codegen drops a guard on a division nothing currently proves.
    #[test]
    fn test_div_guard_rerun_resets_a_node_the_set_no_longer_names() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 4));
        let mut p = HirProgram::new();
        p.push_function(fn_with(vec![ret(div)]));
        compute(&mut p);
        assert_eq!(
            div_guards(&p),
            vec![(
                HirNodeId::new(10),
                axle_hir::DivGuard::ProvenPositiveDivisor
            )]
        );
        // Rewrite the divisor to a value the rule declines, then re-run.
        let HirStmtKind::Return(Some(e)) = &mut p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one return statement");
        };
        let HirExprKind::ArithBinary(a) = &mut e.kind else {
            unreachable!("the fixture return value is an arithmetic binary");
        };
        *a.rhs = int_lit(2, 0);
        compute(&mut p);
        assert!(p.div_guard_safe.is_empty());
        assert_eq!(
            div_guards(&p),
            vec![(HirNodeId::new(10), axle_hir::DivGuard::Checked)]
        );
    }

    /// The pass is documented idempotent — it rebuilds the set from scratch.
    /// A stale id surviving a rerun would let codegen elide the guard of a
    /// node an earlier HIR shape once justified and a rewrite has since
    /// invalidated.
    #[test]
    fn test_div_guard_rerun_clears_a_stale_entry() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 0));
        let mut p = HirProgram::new();
        p.push_function(fn_with(vec![ret(div)]));
        p.div_guard_safe.insert(HirNodeId::new(777));
        compute(&mut p);
        assert!(!p.div_guard_safe.contains(&HirNodeId::new(777)));
    }

    /// The journal names the *missing premise*, on both paths. Before this, a
    /// declined division left nothing behind but the absence of its id from
    /// the safe set — "why is this still guarded" had no answer but the pass's
    /// own source.
    #[test]
    fn test_run_records_why_a_division_was_declined() {
        use axle_hir::decision::{recorder, Blocker, Outcome};

        // `x / 2` qualifies; `x / y` does not, and the two must be
        // distinguishable in the record, not just in the set.
        let f = fn_with(vec![
            ret(div_mod(1, ArithOp::Div, int_lit(2, 8), int_lit(3, 2))),
            ret(div_mod(4, ArithOp::Div, int_lit(5, 8), local_i64(6, 0))),
        ]);
        let r = recorder().expect("nothing else is recording");
        let _ = run(f);
        let log = r.take();

        let applied: Vec<_> = log.iter().filter(|d| d.outcome.applied()).collect();
        assert_eq!(applied.len(), 1, "one literal divisor qualifies: {log:?}");
        assert_eq!(applied[0].node, Some(HirNodeId(1)));

        let declined: Vec<_> = log.iter().filter(|d| !d.outcome.applied()).collect();
        assert_eq!(
            declined.len(),
            1,
            "one non-literal divisor is refused: {log:?}"
        );
        assert_eq!(declined[0].node, Some(HirNodeId(4)));
        assert_eq!(
            declined[0].outcome,
            Outcome::Declined(Blocker::DivisorNotLiteral),
            "the refusal must name the premise that was missing, not the symptom"
        );
    }

    /// A local operand, for the non-literal divisor above.
    fn local_i64(id: u32, slot: u32) -> HirExpr {
        node(id, HirType::I64, HirExprKind::Local(LocalId::new(slot)))
    }
}

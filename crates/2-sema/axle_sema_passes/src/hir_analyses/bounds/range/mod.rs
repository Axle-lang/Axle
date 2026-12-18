//! Value-range analysis — stamp `BoundsCheckPolicy::Elided` on every array
//! index proven within `[0, N)` of a static-length receiver.
//!
//! It forward-propagates a per-function abstract environment (`LocalId →
//! Interval`, over `axle_interval`) and, at every `arr[idx]` whose
//! receiver carries the stamped `HirLenSource::Const(n)`, elides the runtime
//! guard when the index interval provably fits `[0, n)` — the same field codegen
//! dispatches its own guard on, so proving `idx < n` bounds the very allocation
//! the `inbounds` GEP is built against. Codegen then drops the
//! `icmp uge idx, n → axle_panic_oob`.
//!
//! Conservative by construction, because a wrongly-elided check is a memory hole:
//! the default everywhere is ⊤, which never fits any length; a local whose address
//! is taken is poisoned (a store through the alias is invisible to this
//! value-blind pass); and only a constant length is handled — a `Header` length
//! is a runtime value this engine has no numeral for and an `Unknown` one is no
//! length at all, so both stay `Checked`.
//!
//! The pass only ever writes `Elided`, never `Checked`, so it can tighten a guard
//! away but never re-introduce one — an index already proven at lowering is
//! untouched, and an un-run pass leaves every guard in place (correct, just
//! unoptimised).

mod callees;
mod carry;
mod collect;
mod counter;
mod ctx;
mod driver;
mod edge;
mod env;
mod eval;
mod eval_pure;
mod expression_facts;
mod held_range;
mod interp;
mod jumps;
mod loop_exec;
mod loop_guard;
mod narrow;
mod place;
mod remainder;
mod sealed_tables;
mod shifted;
mod try_catch;
mod window;
#[cfg(test)]
mod window_tests;

pub(crate) use callees::CalleeSummaries;
pub(crate) use collect::modulus_ceilings;
pub(crate) use ctx::{RangeCtx, RangeMode};
pub(crate) use driver::{interpret_with_param_seeds, prove_windows, run};

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId};
    use axle_hir_core::ops::{ArithOp, CmpOp};
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
    use axle_hir_core::verdict::{
        AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness, ProvenRange, RangeSignedness,
    };
    use axle_interval::Interval;

    use axle_hir::expr::{
        HirArithBinary, HirAssignExpr, HirCallTarget, HirCmpBinary, HirExpr, HirExprKind,
        HirIndexExpr, HirLValue, HirRangeBinary,
    };
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{
        HirBlock, HirForOfStmt, HirForPattern, HirLoopMeta, HirStmt, HirStmtKind, HirVariableDecl,
        HirWhileStmt,
    };
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use super::*;

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn int_lit(n: i128) -> HirExpr {
        node(HirType::I64, HirExprKind::IntLiteral(n))
    }

    fn arr_static(n: u64) -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(n),
        }
    }

    /// A `receiver[idx]` read whose receiver is a static array of length `n`,
    /// carrying the `Const(n)` stamp lowering gives such a receiver — the pass
    /// reads the stamp, so a fixture without one tests a shape sema never
    /// produces.
    fn index_read(n: u64, receiver_local: u32, idx: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(node(
                    arr_static(n),
                    HirExprKind::Local(LocalId::new(receiver_local)),
                )),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::Signed,
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Const(n),
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn var_decl(local: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: format!("v{local}"),
                ty: HirType::I32,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    fn local_read(id: u32) -> HirExpr {
        node(HirType::I64, HirExprKind::Local(LocalId::new(id)))
    }

    /// `i32`-typed variants — the width where two's-complement overflow bites
    /// the value-range analysis (the bug-hunter scenarios).
    fn arith_i32(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    fn int_lit_i32(n: i128) -> HirExpr {
        node(HirType::I32, HirExprKind::IntLiteral(n))
    }

    fn local_read_i32(id: u32) -> HirExpr {
        node(HirType::I32, HirExprKind::Local(LocalId::new(id)))
    }

    fn func(body: HirBlock) -> HirFunction {
        HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    /// A one-function program whose locals are registered with the given
    /// `(id, ty)` pairs — needed so `env_set` sees each local's declared width
    /// and applies the two's-complement store clamp.
    fn func_with_locals(body: HirBlock, locals: &[(u32, HirType)]) -> HirFunction {
        let locals = locals
            .iter()
            .map(|(id, ty)| axle_hir::program::HirLocal {
                id: LocalId::new(*id),
                ty: ty.clone(),
                ..Default::default()
            })
            .collect();
        HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body,
            span: Span::dummy(),
            locals,
            ..Default::default()
        }
    }

    /// Run the analysis on a one-function program and collect every
    /// `HirExprKind::Index` node's stamped bounds policy.
    fn run_and_collect(f: HirFunction) -> Vec<BoundsCheckPolicy> {
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        collect_checks(&p.functions[0].body)
    }

    fn collect_checks(body: &HirBlock) -> Vec<BoundsCheckPolicy> {
        struct CheckCollector {
            checks: Vec<BoundsCheckPolicy>,
        }
        impl HirVisit for CheckCollector {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Index(i) = &e.kind {
                    self.checks.push(i.check.value);
                }
                walk_hir_expr(self, e);
            }
        }
        let mut collector = CheckCollector { checks: Vec::new() };
        collector.visit_block(body);
        collector.checks
    }

    #[test]
    fn test_run_forof_zero_to_n_index_into_static_array_is_elided() {
        // for (i of 0..8) { let x = arr[i]; }  with arr : i32[8]
        // → i ∈ [0,7] ⊂ [0,8) → the bounds check is elided.
        let idx = local_read(0);
        let body_stmt = var_decl(2, index_read(8, 1, idx));
        let range = node(
            HirType::Range(Box::new(HirType::I64)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo: Box::new(int_lit(0)),
                hi: Box::new(int_lit(8)),
                signedness: RangeSignedness::MixedSigned,
            }),
        );
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: range,
                body: HirBlock::new(vec![body_stmt], Span::dummy()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let checks = run_and_collect(func(HirBlock::new(vec![for_of], Span::dummy())));
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }

    /// The two positions that carry a `ProvenRange` must agree with the
    /// recording map, node for node: the interval on the operand slot is the
    /// one keyed by that operand's id, and nothing else is claimed.
    #[test]
    fn test_run_div_operand_ranges_agree_with_the_recorded_intervals() {
        // `12 / 4` — distinct ids on the two operands, so a writer that put
        // one operand's interval in the other's slot fails here.
        let div = div_at(
            10,
            node_at(11, HirExprKind::IntLiteral(12)),
            node_at(12, HirExprKind::IntLiteral(4)),
        );
        let mut p = HirProgram::new();
        p.push_function(func(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(div), Span::dummy())],
            Span::dummy(),
        )));
        run(&mut p);
        let (lhs, rhs, lhs_id, rhs_id) = first_div_ranges(&p);
        assert_eq!(
            lhs.interval(),
            p.nonneg_values.get(&lhs_id).copied(),
            "the dividend slot and its recorded interval disagree"
        );
        assert_eq!(
            rhs.interval(),
            p.nonneg_values.get(&rhs_id).copied(),
            "the divisor slot and its recorded interval disagree"
        );
        assert!(
            rhs.interval().is_some_and(|iv| iv.is_positive()),
            "a literal `4` divisor is bounded below by one"
        );
    }

    /// An operand the interpreter cannot bound leaves its slot at the default
    /// that claims nothing, while a bounded operand states its own proof — the
    /// recording map holds the divisor's and nothing for the dividend. A false
    /// bound here licenses arbitrary miscompilation downstream.
    #[test]
    fn test_run_unbounded_div_operand_keeps_the_no_claim_default() {
        // `p / 4` with `p` a parameter — ⊤, so nothing is proven about the
        // dividend; the literal divisor is proven on its own.
        let div = div_at(
            10,
            node_at(11, HirExprKind::Param(ParamId::new(0))),
            node_at(12, HirExprKind::IntLiteral(4)),
        );
        let mut p = HirProgram::new();
        p.push_function(func(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(div), Span::dummy())],
            Span::dummy(),
        )));
        run(&mut p);
        let (lhs, rhs, lhs_id, rhs_id) = first_div_ranges(&p);
        assert!(
            !p.nonneg_values.contains_key(&lhs_id),
            "an unproven dividend must not be recorded"
        );
        assert_eq!(
            p.nonneg_values.get(&rhs_id).copied(),
            Some(Interval::constant(4)),
            "a proven divisor is recorded though the dividend is not"
        );
        assert_eq!(*lhs, ProvenRange::Unknown);
        assert_eq!(*rhs, ProvenRange::Proven(Interval::range(4, 4)));
    }

    /// `let d = (k & 7) + 1; x / d` with `x` of unknown sign: the divisor is
    /// proven `[1, 8]` on its own, so the divisor's recording must not wait for
    /// the dividend, and `positive_range` then drops the guard.
    #[test]
    fn test_run_masked_plus_one_divisor_under_an_unknown_dividend_drops_the_guard() {
        const DIVISOR_NODE: u32 = 12;
        let masked = node(
            HirType::I64,
            HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
                signedness: Default::default(),
                op: axle_hir_core::ops::BitOp::And,
                lhs: Box::new(node(HirType::I64, HirExprKind::Param(ParamId::new(1)))),
                rhs: Box::new(int_lit(7)),
            }),
        );
        let divisor_decl = var_decl(1, arith(ArithOp::Add, masked, int_lit(1)));
        let div = div_at(
            10,
            node_at(11, HirExprKind::Param(ParamId::new(0))),
            node_at(DIVISOR_NODE, HirExprKind::Local(LocalId::new(1))),
        );
        let mut p = HirProgram::new();
        p.push_function(func(HirBlock::new(
            vec![
                divisor_decl,
                HirStmt::new(HirStmtKind::Expression(div), Span::dummy()),
            ],
            Span::dummy(),
        )));
        run(&mut p);
        assert_eq!(
            p.nonneg_values.get(&HirNodeId::new(DIVISOR_NODE)).copied(),
            Some(Interval::range(1, 8))
        );
        crate::hir_analyses::positive_range::run(&mut p);
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[1].kind else {
            unreachable!("the fixture's second statement is the division");
        };
        let HirExprKind::ArithBinary(a) = &e.kind else {
            unreachable!("the fixture expression is an arithmetic binary");
        };
        assert_eq!(
            *a.div_facts().guard,
            axle_hir_core::verdict::DivGuard::ProvenPositiveDivisor
        );
    }

    /// The other carrying position: a call's argument slots must be positional
    /// and agree, entry by entry, with the recording map. A non-integer or
    /// unbounded argument holds a slot that claims nothing rather than shifting
    /// its neighbour's bound into it.
    #[test]
    fn test_run_call_argument_ranges_agree_with_the_recorded_intervals() {
        let call = HirExpr::new(
            HirNodeId::new(10),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![
                    node_at(11, HirExprKind::Param(ParamId::new(0))),
                    node_at(12, HirExprKind::IntLiteral(7)),
                ],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let mut p = HirProgram::new();
        p.push_function(func(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), Span::dummy())],
            Span::dummy(),
        )));
        run(&mut p);
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("the fixture expression is a call");
        };
        for (k, arg) in c.args.iter().enumerate() {
            assert_eq!(
                c.effect.arg_range(k).interval(),
                p.nonneg_values.get(&arg.id).copied(),
                "argument {k} and its recorded interval disagree"
            );
        }
        assert_eq!(c.effect.arg_range(0), ProvenRange::Unknown);
        assert_eq!(
            c.effect.arg_range(1),
            ProvenRange::Proven(Interval::constant(7))
        );
    }

    /// An `i64` expression node with an explicit id.
    fn node_at(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I64, kind)
    }

    /// `lhs / rhs` at node `id`.
    fn div_at(id: u32, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Div,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    /// The first `Div` / `Mod`'s two operand ranges, with the node ids the
    /// recording map keys them by.
    fn first_div_ranges(
        p: &HirProgram,
    ) -> (
        axle_hir_core::stamp::Stamped<axle_hir_core::verdict::ProvenRange>,
        axle_hir_core::stamp::Stamped<axle_hir_core::verdict::ProvenRange>,
        HirNodeId,
        HirNodeId,
    ) {
        struct DivFactCollector {
            first: Option<(axle_hir_core::verdict::DivFacts, HirNodeId, HirNodeId)>,
        }
        impl HirVisit for DivFactCollector {
            fn visit_expr(&mut self, e: &HirExpr) {
                if self.first.is_none() {
                    if let HirExprKind::ArithBinary(a) = &e.kind {
                        if matches!(a.op, ArithOp::Div | ArithOp::Mod) {
                            self.first = Some((a.div_facts(), a.lhs.id, a.rhs.id));
                        }
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut collector = DivFactCollector { first: None };
        collector.visit_block(&p.functions[0].body);
        let (facts, l, r) = collector.first.expect("the fixture body holds a division");
        (facts.lhs_range, facts.rhs_range, l, r)
    }

    #[test]
    fn test_run_unknown_index_stays_checked() {
        // let x = arr[p];  with an unproven index (Param) → kept Checked.
        let unknown = node(HirType::I64, HirExprKind::Param(ParamId::new(0)));
        let body_stmt = var_decl(2, index_read(8, 1, unknown));
        let checks = run_and_collect(func(HirBlock::new(vec![body_stmt], Span::dummy())));
        assert_eq!(checks, vec![BoundsCheckPolicy::Checked]);
    }

    #[test]
    fn test_run_lcg_modulo_index_proves_nonneg_and_elides() {
        // let seed = 12345;
        // while (true) {
        //     seed = (seed * 1103515245) % 2147483647;   // stays >= 0
        //     let x = arr[seed % 20000];                  // ∈ [0,19999]
        // }                                               // arr : i32[20000]
        // The fixpoint widens `seed` to [0, +inf); `seed % 20000` then
        // fits [0,20000). This is the lemma the whole elision rests on.
        let seed_decl = var_decl(0, int_lit(12345));
        let lcg = arith(
            ArithOp::Mod,
            arith(ArithOp::Mul, local_read(0), int_lit(1103515245)),
            int_lit(2147483647),
        );
        let assign = node(
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(lcg),
            }),
        );
        let idx = arith(ArithOp::Mod, local_read(0), int_lit(20000));
        let use_stmt = var_decl(2, index_read(20000, 1, idx));
        let while_body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(assign), Span::dummy()),
                use_stmt,
            ],
            Span::dummy(),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: while_body,
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let checks = run_and_collect(func(HirBlock::new(
            vec![seed_decl, while_stmt],
            Span::dummy(),
        )));
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }

    #[test]
    fn test_run_i32_overflow_accumulator_modulo_index_stays_checked() {
        // let acc : i32 = 1;
        // while (true) {
        //     acc = acc * 3;           // i32: wraps negative at 3^20
        //     let x = arr[acc % 16];   // arr : i32[16]
        // }
        // `acc` widens to [1, +inf); `acc * 3` overflows i32, so its interval
        // collapses to ⊤ and `acc % 16` spans [-15, 15] — the check must stay
        // Checked, since an elided one here is an out-of-bounds write. `acc` is
        // an i32 local so `env_set` clamps the store too.
        let acc_decl = var_decl(0, int_lit_i32(1));
        let mul = arith_i32(ArithOp::Mul, local_read_i32(0), int_lit_i32(3));
        let assign = node(
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(mul),
            }),
        );
        let idx = arith_i32(ArithOp::Mod, local_read_i32(0), int_lit_i32(16));
        let use_stmt = var_decl(2, index_read(16, 1, idx));
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: HirBlock::new(
                    vec![
                        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy()),
                        use_stmt,
                    ],
                    Span::dummy(),
                ),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let f = func_with_locals(
            HirBlock::new(vec![acc_decl, while_stmt], Span::dummy()),
            &[(0, HirType::I32), (2, HirType::I32)],
        );
        assert_eq!(run_and_collect(f), vec![BoundsCheckPolicy::Checked]);
    }

    #[test]
    fn test_run_i32_lcg_modulo_index_stays_checked() {
        // The same LCG as the i64 elision test, but at i32 width: `seed *
        // 1103515245` overflows i32 immediately, so the product is ⊤, the
        // modulo is symmetric, and the index cannot be proven non-negative —
        // Checked. (In i64 the product fits, so it elides; here it must not.)
        let seed_decl = var_decl(0, int_lit_i32(12345));
        let lcg = arith_i32(
            ArithOp::Mod,
            arith_i32(ArithOp::Mul, local_read_i32(0), int_lit_i32(1103515245)),
            int_lit_i32(2147483647),
        );
        let assign = node(
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(lcg),
            }),
        );
        let idx = arith_i32(ArithOp::Mod, local_read_i32(0), int_lit_i32(20000));
        let use_stmt = var_decl(2, index_read(20000, 1, idx));
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: HirBlock::new(
                    vec![
                        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy()),
                        use_stmt,
                    ],
                    Span::dummy(),
                ),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let f = func_with_locals(
            HirBlock::new(vec![seed_decl, while_stmt], Span::dummy()),
            &[(0, HirType::I32), (2, HirType::I32)],
        );
        assert_eq!(run_and_collect(f), vec![BoundsCheckPolicy::Checked]);
    }

    /// `let i = 2; while (i <= 9) { i = i + 1; }` files what the guard compared:
    /// the counter's entry value on the first test, and the limit on every one.
    #[test]
    fn test_run_while_guard_files_the_operand_intervals() {
        let guard = HirExpr::new(
            HirNodeId::new(40),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::LessEq,
                lhs: Box::new(local_read(0)),
                rhs: Box::new(int_lit(9)),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
            }),
        );
        let advance = node(
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(arith(ArithOp::Add, local_read(0), int_lit(1))),
            }),
        );
        let counting = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: guard,
                body: HirBlock::new(
                    vec![HirStmt::new(
                        HirStmtKind::Expression(advance),
                        Span::dummy(),
                    )],
                    Span::dummy(),
                ),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(func(HirBlock::new(
            vec![var_decl(0, int_lit(2)), counting],
            Span::dummy(),
        )));
        run(&mut p);
        let filed = p
            .loop_guard_ranges
            .get(&HirNodeId::new(40))
            .expect("the guard of a `while` is filed");
        assert_eq!(filed.first_test.lhs, Interval::constant(2));
        assert_eq!(filed.first_test.rhs, Interval::constant(9));
        assert_eq!(filed.every_test.rhs, Interval::constant(9));
    }

    /// A guard under a `do-while` is tested after the body, so the entry state
    /// is not the state it first sees: nothing is filed for it.
    #[test]
    fn test_run_do_while_guard_files_nothing() {
        let guard = HirExpr::new(
            HirNodeId::new(41),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::LessEq,
                lhs: Box::new(local_read(0)),
                rhs: Box::new(int_lit(9)),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
            }),
        );
        let looping = HirStmt::new(
            HirStmtKind::DoWhile(axle_hir::stmt::HirDoWhileStmt {
                body: HirBlock::new(vec![], Span::dummy()),
                condition: guard,
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(func(HirBlock::new(
            vec![var_decl(0, int_lit(2)), looping],
            Span::dummy(),
        )));
        run(&mut p);
        assert!(p.loop_guard_ranges.is_empty());
    }

    /// The reserved id is refused as a key, so two synthetic nodes cannot
    /// share one fact.
    ///
    /// Every node built outside lowering carries `HirNodeId::SYNTHETIC`, and
    /// the union in `run` is keyed on ids being unique per node. This one is
    /// not: a mark filed under it would answer for every unminted node in the
    /// program, and codegen reads that answer to drop a bounds check.
    #[test]
    fn test_mark_nonneg_synthetic_id_records_nothing() {
        let ctx = RangeCtx::for_test(HashSet::new());
        ctx.mark_nonneg(HirNodeId::SYNTHETIC, Interval::constant(7));
        ctx.mark_return(HirNodeId::SYNTHETIC, Interval::constant(7));
        assert!(
            ctx.nonneg.borrow().is_empty() && ctx.ret_ranges.borrow().is_empty(),
            "the reserved id must not become a key — it is shared by every \
             node no minter issued"
        );
    }

    /// The control: a minted id records, so the refusal above is a refusal and
    /// not a recorder that files nothing.
    #[test]
    fn test_mark_nonneg_minted_id_records_its_interval() {
        let ctx = RangeCtx::for_test(HashSet::new());
        ctx.mark_nonneg(HirNodeId::FIRST, Interval::constant(7));
        ctx.mark_return(HirNodeId::FIRST, Interval::constant(7));
        assert_eq!(ctx.nonneg.borrow().len(), 1);
        assert_eq!(ctx.ret_ranges.borrow().len(), 1);
    }

    /// `for (i of 0..hi) { body }` with the induction variable at local 0 — the
    /// shape a literal-lower-bound `for-of` lowers to.
    fn for_of_below(hi: HirExpr, body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: node(
                    HirType::Range(Box::new(HirType::I64)),
                    HirExprKind::RangeBinary(HirRangeBinary {
                        inclusive: false,
                        lo: Box::new(int_lit(0)),
                        hi: Box::new(hi),
                        signedness: RangeSignedness::MixedSigned,
                    }),
                ),
                body: HirBlock::new(body, Span::dummy()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        )
    }

    /// `local = value;` as a statement.
    fn assign_stmt(l: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(node(
                HirType::I64,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(l)),
                    value: Box::new(value),
                }),
            )),
            Span::dummy(),
        )
    }

    /// `local = local + step;`.
    fn bump(l: u32, step: i128) -> HirStmt {
        assign_stmt(l, arith(ArithOp::Add, local_read(l), int_lit(step)))
    }

    /// `local < hi` as a loop guard.
    fn less_than(l: u32, hi: i128) -> HirExpr {
        node(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(local_read(l)),
                rhs: Box::new(int_lit(hi)),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    /// `local >= lo` as a loop guard.
    fn at_least(l: u32, lo: i128) -> HirExpr {
        node(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::GreaterEq,
                lhs: Box::new(local_read(l)),
                rhs: Box::new(int_lit(lo)),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    /// `while (condition) { body }`.
    fn while_loop(condition: HirExpr, body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition,
                body: HirBlock::new(body, Span::dummy()),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        )
    }

    #[test]
    fn test_run_index_at_length_is_checked() {
        // `arr[8]` into `i32[8]`: the first out-of-range value, one past the last
        // slot the window admits.
        let body = vec![var_decl(2, index_read(8, 1, int_lit(8)))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_index_at_the_last_slot_is_elided() {
        // The twin of the one-past case: `arr[7]` into `i32[8]` is in range, so
        // the judgment is not simply refusing every literal.
        let body = vec![var_decl(2, index_read(8, 1, int_lit(7)))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_run_index_one_past_a_length_one_array_is_checked() {
        let body = vec![var_decl(2, index_read(1, 1, int_lit(1)))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_index_zero_in_a_length_one_array_is_elided() {
        let body = vec![var_decl(2, index_read(1, 1, int_lit(0)))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_run_index_into_a_zero_length_array_is_checked() {
        // Length zero admits no index at all, so the zero index must keep its guard.
        let body = vec![var_decl(2, index_read(0, 1, int_lit(0)))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_negative_literal_index_is_checked() {
        let body = vec![var_decl(2, index_read(8, 1, int_lit(-1)))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_index_local_whose_address_is_taken_stays_checked() {
        // `&i` lets a store through an alias move `i` where this value-blind
        // pass cannot see, so the literal it was given proves nothing.
        let body = vec![
            var_decl(0, int_lit(0)),
            HirStmt::new(
                HirStmtKind::Expression(node(
                    HirType::I64,
                    HirExprKind::AddrOf(Box::new(local_read(0))),
                )),
                Span::dummy(),
            ),
            var_decl(2, index_read(8, 1, local_read(0))),
        ];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_index_local_with_no_address_taken_is_elided() {
        // The twin of the address-taken case: the same local, never aliased,
        // holds its literal and the read is elided.
        let body = vec![
            var_decl(0, int_lit(0)),
            var_decl(2, index_read(8, 1, local_read(0))),
        ];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_run_for_of_exclusive_bound_one_past_the_length_is_checked() {
        // `for (i of 0..9) arr[i]` into `i32[8]` reaches index 8, which the
        // exclusive bound admits and the array does not.
        let body = vec![var_decl(2, index_read(8, 1, local_read(0)))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(
                vec![for_of_below(int_lit(9), body)],
                Span::dummy()
            ))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_for_of_index_plus_one_past_the_length_is_checked() {
        // `for (i of 0..8) arr[i + 1]`: `i + 1` reaches 8, one past the end.
        let index = arith(ArithOp::Add, local_read(0), int_lit(1));
        let body = vec![var_decl(2, index_read(8, 1, index))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(
                vec![for_of_below(int_lit(8), body)],
                Span::dummy()
            ))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_for_of_index_plus_one_inside_the_length_is_elided() {
        // The twin: `for (i of 0..7) arr[i + 1]` stays within `[1, 7]`.
        let index = arith(ArithOp::Add, local_read(0), int_lit(1));
        let body = vec![var_decl(2, index_read(8, 1, index))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(
                vec![for_of_below(int_lit(7), body)],
                Span::dummy()
            ))),
            vec![BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_run_for_of_index_minus_one_at_zero_is_checked() {
        // `for (i of 0..8) arr[i - 1]`: at `i = 0` the index is `-1`, so the
        // lower bound must hold the guard even though the upper bound is fine.
        let index = arith(ArithOp::Sub, local_read(0), int_lit(1));
        let body = vec![var_decl(2, index_read(8, 1, index))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(
                vec![for_of_below(int_lit(8), body)],
                Span::dummy()
            ))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_for_of_bound_at_i32_max_stays_checked() {
        // A bound at the top of the width is a huge window, not a literal the
        // array could be indexed by.
        let body = vec![var_decl(2, index_read(8, 1, local_read(0)))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(
                vec![for_of_below(int_lit(2147483647), body)],
                Span::dummy()
            ))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_for_of_unknown_bound_parameter_stays_checked() {
        // `for (i of 0..n) arr[i]` with `n` a parameter: no value for the bound,
        // so the induction variable has no upper bound to offer the access.
        let bound = node(HirType::I64, HirExprKind::Param(ParamId::new(0)));
        let body = vec![var_decl(2, index_read(8, 1, local_read(0)))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(
                vec![for_of_below(bound, body)],
                Span::dummy()
            ))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_while_increment_before_the_read_past_the_guard_is_checked() {
        // `while (i < 8) { i = i + 1; arr[i]; }` — the read follows the increment,
        // so the last iteration reads index 8, which the guard never saw.
        let body = vec![
            var_decl(0, int_lit(0)),
            while_loop(
                less_than(0, 8),
                vec![bump(0, 1), var_decl(2, index_read(8, 1, local_read(0)))],
            ),
        ];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_while_read_before_the_increment_under_the_guard_is_elided() {
        // The twin: `while (i < 8) { arr[i]; i = i + 1; }` reads each index while
        // the guard still holds.
        let body = vec![
            var_decl(0, int_lit(0)),
            while_loop(
                less_than(0, 8),
                vec![var_decl(2, index_read(8, 1, local_read(0))), bump(0, 1)],
            ),
        ];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_run_while_decrement_before_the_read_below_zero_is_checked() {
        // `while (i >= 0) { i = i - 1; arr[i]; }` — the read sees `i = -1` on the
        // last pass, after the guard that bounded it from below has run.
        let body = vec![
            var_decl(0, int_lit(7)),
            while_loop(
                at_least(0, 0),
                vec![bump(0, -1), var_decl(2, index_read(8, 1, local_read(0)))],
            ),
        ];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Checked]
        );
    }

    #[test]
    fn test_run_while_read_before_the_decrement_under_the_guard_is_elided() {
        // The twin: `while (i >= 0) { arr[i]; i = i - 1; }` from `i = 7` reads
        // only indices in `[0, 7]`.
        let body = vec![
            var_decl(0, int_lit(7)),
            while_loop(
                at_least(0, 0),
                vec![var_decl(2, index_read(8, 1, local_read(0))), bump(0, -1)],
            ),
        ];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Elided]
        );
    }

    #[test]
    fn test_run_remainder_of_a_parameter_index_stays_checked() {
        // `arr[p % 8]` for an unknown `p`: a signed remainder takes negative values
        // for a negative dividend, so it is not a valid index on its own.
        let dividend = node(HirType::I64, HirExprKind::Param(ParamId::new(0)));
        let index = arith(ArithOp::Mod, dividend, int_lit(8));
        let body = vec![var_decl(2, index_read(8, 1, index))];
        assert_eq!(
            run_and_collect(func(HirBlock::new(body, Span::dummy()))),
            vec![BoundsCheckPolicy::Checked]
        );
    }
}

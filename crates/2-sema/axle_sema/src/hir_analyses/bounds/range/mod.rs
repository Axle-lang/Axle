//! Value-range analysis — stamp `BoundsCheckPolicy::Elided` on every array
//! index proven within `[0, N)` of a static-length receiver.
//!
//! It forward-propagates a per-function abstract environment (`LocalId →
//! Interval`, over `axle_sema_kernel::interval`) and, at every `arr[idx]` whose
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
mod ctx;
mod env;
mod eval;
mod eval_pure;
mod interp;
mod jumps;
mod loop_guard;
mod narrow;
mod place;
mod remainder;
mod sealed_tables;
mod try_catch;

use std::cell::RefCell;
use std::collections::HashMap;

use axle_hir::query::return_sites::return_value_nodes;
use axle_hir::{HirFunction, HirLoopGuardRanges, HirNodeId, HirProgram, LocalId, ParamId};

use axle_hir_facts::int::ty_range::int_type_range;
use axle_sema_kernel::interval::Interval;

use collect::{collect_poisoned, collect_rewritten_params, collect_widen_thresholds};

pub(crate) use callees::CalleeSummaries;
pub(crate) use collect::modulus_ceilings;
pub(crate) use ctx::{RangeCtx, RangeMode};

/// Entry point — stamp `BoundsCheckPolicy::Elided` on every provably
/// in-bounds index across the program's user functions. Skips native /
/// async / carried-template bodies (mirrors `div_guard`): async frames are
/// rewritten before this phase, and native / carried bodies carry no
/// user-authored index loops to optimise.
pub(crate) fn run(program: &mut HirProgram) {
    // Node-ids proven `>= 0` with their interval, accumulated across functions
    // then assigned after the mutable-borrow loop closes. A flat union is
    // correct because a *minted* node-id is program-globally unique and never
    // re-issued, so no key repeats — `HirNodeId::is_table_keyable` keeps the
    // one id outside that space from being a key at all.
    let mut nonneg_all: HashMap<HirNodeId, Interval> = HashMap::new();
    let mut loop_guards_all: HashMap<HirNodeId, HirLoopGuardRanges> = HashMap::new();
    for f in program.iter_rewritable_functions_mut() {
        // The intraprocedural pass seeds no parameter: a `Param` read is ⊤,
        // so nothing is proven from a parameter's value. `nonneg_params`
        // supplies the interprocedural seeds in a later re-interpretation.
        let marks = interpret_function(f, HashMap::new(), CalleeSummaries::default());
        nonneg_all.extend(marks.nonneg);
        loop_guards_all.extend(marks.loop_guards);
    }
    program.set_nonneg_values(nonneg_all);
    program.set_loop_guard_ranges(loop_guards_all);
}

/// Re-interpret a single stamped function with `param_seeds` initialising its
/// parameter reads, returning the additional non-negativity marks its body
/// proves. Skips the bodies [`run`] skips (async frame / carried generic body):
/// an async frame is a coroutine machine whose parameter is the frame pointer,
/// and a carried body already froze its decisions at stdlib-build time.
///
/// The carried-body half of that skip costs no elision: what a re-interpretation
/// would prove on a stdlib generic — a masked index, a width-derived length —
/// the lowering-time mask inference and the const-propagated widths already
/// prove before this pass sees the body. So the skip keeps the frozen decisions
/// frozen without giving anything up.
///
/// Called by [`crate::hir_analyses::nonneg_params`] once the interprocedural
/// seed of a fully-visible free function is known; the caller unions the marks
/// into [`HirProgram::nonneg_values`].
pub(crate) fn interpret_with_param_seeds(
    f: &mut HirFunction,
    param_seeds: HashMap<ParamId, Interval>,
    callees: &CalleeSummaries,
) -> RangeMarks {
    if !f.is_rewritable_body() {
        return RangeMarks::default();
    }
    interpret_function(f, param_seeds, callees.clone())
}

/// Interpret one function body to the range fixpoint under `param_ranges`
/// (empty for the intraprocedural pass), stamping `BoundsCheckPolicy::Elided`
/// on its provably-in-bounds indices and returning the `HirNodeId → Interval`
/// non-negativity marks recorded at the positions codegen reads (a `Call`
/// argument, a `Div` / `Mod` operand).
///
/// A seed describes a parameter's value **on entry** and a `Param` read answers
/// it for the whole body, so a parameter the body writes is dropped from the
/// seeds: after `v = v - 4` the read would still say what `v` held before.
fn interpret_function(
    f: &mut HirFunction,
    mut param_ranges: HashMap<ParamId, Interval>,
    callees: CalleeSummaries,
) -> RangeMarks {
    let local_ranges: HashMap<LocalId, Interval> = f
        .locals
        .iter()
        .filter_map(|l| int_type_range(&l.ty).map(|iv| (l.id, iv)))
        .collect();
    let rewritten = collect_rewritten_params(&f.body);
    param_ranges.retain(|id, _| !rewritten.contains(id));
    let poisoned = collect_poisoned(&f.body);
    let widen_thresholds = collect_widen_thresholds(&f.body, &callees);
    let mut ctx = RangeCtx {
        poisoned,
        local_ranges,
        widen_thresholds,
        param_ranges,
        element_ranges: RefCell::new(HashMap::new()),
        nonneg: RefCell::new(HashMap::new()),
        ret_ranges: RefCell::new(HashMap::new()),
        loop_guards: RefCell::new(HashMap::new()),
        callees,
        jump_frames: RefCell::new(Vec::new()),
    };
    // Computed against the context it joins, so the first evaluation of a stored
    // value sees no table intervals at all.
    ctx.element_ranges = RefCell::new(sealed_tables::element_ranges(&ctx, &f.body));
    // The **function-body** entry point, not `exec_block`: a body's trailing
    // expression is a return value and has to be recorded as one, and only a
    // caller holding the `HirFunction` can tell it apart from a nested block's
    // value.
    let _ = interp::exec_function_body(&ctx, f, env::Env::new(), RangeMode::Stamp);
    let marks = RangeMarks {
        nonneg: ctx.nonneg.into_inner(),
        returns: ctx.ret_ranges.into_inner(),
        loop_guards: ctx.loop_guards.into_inner(),
    };
    debug_assert!(
        marks
            .returns
            .keys()
            .all(|id| return_value_nodes(f).contains(id)),
        "every recorded return interval must belong to a node \
         `query::return_sites` enumerates — the summary producer reads the list, \
         so a node recorded outside it is one the producer will never join over"
    );
    marks
}

/// What one body's interpretation recorded.
#[derive(Default)]
pub(crate) struct RangeMarks {
    /// Node-ids proven `>= 0`, keyed to the full proven interval — what
    /// [`HirProgram::nonneg_values`] is built from.
    pub(crate) nonneg: HashMap<HirNodeId, Interval>,
    /// Every `return` value's interval, unfiltered — read only by the summary
    /// producer in `hir_analyses::nonneg_params`.
    pub(crate) returns: HashMap<HirNodeId, Interval>,
    /// The operand intervals of every `while` guard, keyed by the guard's node —
    /// what [`HirProgram::loop_guard_ranges`] is built from.
    pub(crate) loop_guards: HashMap<HirNodeId, HirLoopGuardRanges>,
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    use axle_hir::{
        AccessBytes, ArithOp, ArraySize, BoundsCheckPolicy, CmpOp, FunctionId, HirArithBinary,
        HirAssignExpr, HirBlock, HirCallTarget, HirCmpBinary, HirExpr, HirExprKind, HirForOfStmt,
        HirForPattern, HirFunction, HirIndexExpr, HirLValue, HirLenSource, HirLoopMeta, HirNodeId,
        HirRangeBinary, HirStmt, HirStmtKind, HirType, HirVariableDecl, HirWhileStmt,
        IndexSignedness, ProvenRange, RangeSignedness, ScalarSignedness,
    };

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
                check: BoundsCheckPolicy::Checked,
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
            .map(|(id, ty)| axle_hir::HirLocal {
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
        struct CheckCollector(Vec<BoundsCheckPolicy>);
        impl HirVisit for CheckCollector {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Index(i) = &e.kind {
                    self.0.push(i.check);
                }
                walk_hir_expr(self, e);
            }
        }
        let mut collector = CheckCollector(Vec::new());
        collector.visit_block(body);
        collector.0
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
    /// recording map, which needs both, stays silent. A false bound here
    /// licenses arbitrary miscompilation downstream.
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
        assert!(p.nonneg_values.is_empty());
        let (lhs, rhs, _, _) = first_div_ranges(&p);
        assert_eq!(*lhs, ProvenRange::Unknown);
        assert_eq!(*rhs, ProvenRange::Proven(Interval::range(4, 4)));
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
            HirExprKind::Call(axle_hir::HirCallExpr {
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
        axle_hir::Stamped<axle_hir::ProvenRange>,
        axle_hir::Stamped<axle_hir::ProvenRange>,
        HirNodeId,
        HirNodeId,
    ) {
        struct DivFactCollector(Option<(axle_hir::DivFacts, HirNodeId, HirNodeId)>);
        impl HirVisit for DivFactCollector {
            fn visit_expr(&mut self, e: &HirExpr) {
                if self.0.is_none() {
                    if let HirExprKind::ArithBinary(a) = &e.kind {
                        if matches!(a.op, ArithOp::Div | ArithOp::Mod) {
                            self.0 = Some((a.div_facts(), a.lhs.id, a.rhs.id));
                        }
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut collector = DivFactCollector(None);
        collector.visit_block(&p.functions[0].body);
        let (facts, l, r) = collector.0.expect("the fixture body holds a division");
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
            HirStmtKind::DoWhile(axle_hir::HirDoWhileStmt {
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
}

//! Variable-divisor guard elision — stamp `DivGuard::ProvenPositiveDivisor` on
//! every signed `Div` / `Mod` whose divisor is proven `>= 1` by the
//! two's-complement-aware value-range analysis.
//!
//! [`super::div_guard`] proves only a **literal** divisor `>= 1`; a *variable*
//! one cannot be trusted from surface arithmetic, since a "monotone" local
//! (`let d = 1; d += C`) can wrap past `INT_MAX` back to `0` / `-1` — exactly
//! what the elided guard protects against.
//!
//! This pass is the wiring its doc names: [`crate::hir_analyses::range`] drains
//! the divisor's converged [`Interval`] into [`HirProgram::nonneg_values`],
//! already confined to the type's value range by the engine's widening, so a
//! floor proven `>= 1` genuinely excludes both `0` and `-1` — the two
//! signed-`idiv` trap inputs — and the guard is dead.
//!
//! "Proven" is `hir_analyses::nonneg_facts`'s answer, not [`Interval::is_positive`]'s.
//! They differ on ⊥, and only there: an empty interval is *vacuously* bounded below
//! by one, which reads as a proof of a value that cannot exist. Dropping a division's
//! guard on it turns `x / 0` and `INT_MIN / -1` from a diagnosed trap into undefined
//! behaviour, so the reader that refuses ⊥ is the one this stamp asks.
//!
//! A positive divisor makes the whole signed guard impossible at once
//! (`divisor == 0` AND `divisor == -1 && dividend == INT_MIN`), so codegen
//! (`ops::arith`) drops it off the `idiv`'s critical path.
//!
//! The proof rides on the node as the `ProvenPositiveDivisor` half of its
//! `DivGuard`, read at `ops::div_guard::plan`; this pass only ever **raises**
//! that half, folding into whatever the loop-invariance half carries rather
//! than overwriting it.
//!
//! # Ordering
//!
//! Runs after [`crate::hir_analyses::range`] (which fills `nonneg_values`),
//! named in the schedule `requires`, and after [`super::div_guard`] (which owns the
//! literal and bounded-slot proofs and whose assignment this must fold into).
//! `div_guard` is a transform row, so it ran in an earlier phase and no
//! `requires` here can name it; the whole-pipeline order test holds the
//! position. This pass reads the flow facts `range` proved, so it must stay in the
//! analyses phase, after every motion row. No `AnalysesRun` bit:
//! it only ever adds a proven-safe node, so an un-run pass leaves the
//! literal-divisor proof untouched — correct, just less elision.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ops::ArithOp;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::hir_analyses::nonneg_facts::{interval_proves_positive, SRC_RANGE};

/// Entry point — stamp `ProvenPositiveDivisor` on every `Div` / `Mod` node
/// whose divisor `range` proved `>= 1`. Reads `program.nonneg_values`
/// (filled by [`crate::hir_analyses::range`]); never re-derives an interval.
pub(crate) fn run(program: &mut HirProgram) {
    // Collect under a shared borrow of `nonneg_values`, in a scope that ends
    // before the node write takes `program` mutably.
    let safe: HashSet<HirNodeId> = {
        let mut collector = PositiveDivisorCollector {
            nonneg_values: &program.nonneg_values,
            safe: Vec::new(),
        };
        for f in program.iter_user_functions() {
            collector.visit_block(&f.body);
        }
        collector.safe.into_iter().collect()
    };
    // The node carries the same proof, folded into whatever half is already
    // there rather than assigned: `div_guard` owns the positivity answer for
    // the literal case, and a later loop-invariance proof must not erase it.
    crate::hir_analyses::div_facts::refine(
        program,
        &safe,
        crate::hir_analyses::div_facts::GuardHalf::ProvenPositive,
    );
}

/// Walks a function body collecting the id of every signed `Div` / `Mod`
/// whose divisor node carries a proven `>= 1` interval in `nonneg_values`.
struct PositiveDivisorCollector<'a> {
    nonneg_values: &'a HashMap<HirNodeId, Interval>,
    safe: Vec<HirNodeId>,
}

impl PositiveDivisorCollector<'_> {
    /// `true` when `range` proved the value at `node` is `>= 1` — its recorded
    /// interval excludes both `0` (divide-by-zero) and `-1`
    /// (`INT_MIN / -1` overflow), the two signed-`idiv` trap inputs.
    ///
    /// An entry the single reader refuses — an empty interval, which is
    /// *vacuously* bounded below by one — proves nothing here, exactly like an
    /// absent one: both leave the guard standing.
    fn divisor_is_positive(&self, node: HirNodeId) -> bool {
        self.nonneg_values
            .get(&node)
            .copied()
            .is_some_and(|iv| interval_proves_positive(iv, SRC_RANGE))
    }
}

impl HirVisit for PositiveDivisorCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::ArithBinary(a) = &expr.kind {
            // Mirror `div_guard`'s gate: the signed UB guard only fires on
            // integer `Div` / `Mod`, so stamp the same shape. Insert this
            // `ArithBinary` node's id — the exact key codegen reads.
            if matches!(a.op, ArithOp::Div | ArithOp::Mod)
                && expr.ty.is_integer()
                && self.divisor_is_positive(a.rhs.id)
            {
                self.safe.push(expr.id);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use std::iter;

    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::DivGuard;

    use axle_hir::expr::{HirArithBinary, HirExpr};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn node(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
    }

    fn local_read(id: u32, node_id: u32) -> HirExpr {
        node(node_id, HirType::I64, HirExprKind::Local(LocalId::new(id)))
    }

    /// A `dividend / divisor` `Div` node (`node_id` its own id), reading two
    /// locals; the divisor read carries `divisor_node_id`.
    fn div(node_id: u32, dividend_node: u32, divisor_node: u32) -> HirExpr {
        node(
            node_id,
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Div,
                lhs: Box::new(local_read(0, dividend_node)),
                rhs: Box::new(local_read(1, divisor_node)),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    fn program_with_div(div_expr: HirExpr, nonneg: Vec<(u32, Interval)>) -> HirProgram {
        let mut p = HirProgram::new();
        let f = HirFunction {
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Expression(div_expr),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            ..Default::default()
        };
        p.push_function(f);
        for (id, iv) in nonneg {
            p.nonneg_values.insert(HirNodeId::new(id), iv);
        }
        p
    }

    #[test]
    fn test_positive_divisor_elides_guard() {
        // `x / d` with `range` proving `d ∈ [1, 100]` → the Div node (id 10)
        // is stamped `ProvenPositiveDivisor`.
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(1, 100))]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::ProvenPositiveDivisor);
    }

    #[test]
    fn test_nonneg_but_zero_possible_divisor_keeps_guard() {
        // `d ∈ [0, 100]` is non-negative but NOT `>= 1`: a zero divisor is
        // still possible, so the divide-by-zero guard must stay.
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(0, 100))]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::Checked);
    }

    #[test]
    fn test_untracked_divisor_keeps_guard() {
        // No `nonneg_values` entry for the divisor → nothing proven → guard
        // stays. (`range` did not converge a bound for `d`.)
        let mut p = program_with_div(div(10, 11, 12), vec![]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::Checked);
    }

    #[test]
    fn test_positive_divisor_on_non_div_op_is_ignored() {
        // A positive-`rhs` `Add` is not a guard site — it must never be
        // stamped (the gate is `Div` / `Mod` only).
        let add = node(
            10,
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(local_read(0, 11)),
                rhs: Box::new(local_read(1, 12)),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        );
        let mut p = program_with_div(add, vec![(12, Interval::range(1, 100))]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::Checked);
    }

    /// A proven `>= 1` divisor stamps the node's plan; that proof is what
    /// codegen's `ops::div_guard::plan` reads to drop the guard.
    #[test]
    fn test_positive_range_proven_divisor_stamps_the_node() {
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(1, 100))]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::ProvenPositiveDivisor);
    }

    /// A divisor `range` bounded at zero proves nothing the guard can be
    /// dropped on, so the node keeps the fully-guarded default.
    #[test]
    fn test_positive_range_unproven_divisor_leaves_the_default_on_the_node() {
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(0, 100))]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::Checked);
    }

    /// The magic-multiply half survives this pass: a division already proven
    /// loop-invariant must come out carrying *both* answers, not this one
    /// alone. An assigning writer would silently drop the hoist.
    #[test]
    fn test_positive_range_folds_into_a_loop_invariant_half() {
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(1, 100))]);
        let invariant: HashSet<HirNodeId> = iter::once(HirNodeId::new(10)).collect();
        crate::hir_analyses::div_facts::refine(
            &mut p,
            &invariant,
            crate::hir_analyses::div_facts::GuardHalf::LoopInvariant,
        );
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::MagicMultiplyProvenPositive);
    }

    /// The guard plan of the program's first division.
    fn first_div_guard(p: &HirProgram) -> axle_hir_core::verdict::DivGuard {
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::ArithBinary(a) = &e.kind else {
            unreachable!("the fixture expression is an arithmetic binary");
        };
        *a.div_facts().guard
    }

    /// The divergence this stamp turns on. An empty interval is *vacuously*
    /// bounded below by one, so read as a proof it drops the guard from a
    /// division whose divisor the analysis believes cannot exist — and a
    /// producing analysis that is wrong about reachability then hands `x / 0`
    /// and `INT_MIN / -1` to the hardware. Both halves are asserted on the same
    /// value, so a reader that answered "unproven" to everything would not pass
    /// this off as a test of the refusal.
    #[test]
    fn test_positive_range_empty_divisor_interval_keeps_the_guard() {
        assert!(
            Interval::empty().is_positive(),
            "the lattice reading of ⊥ is vacuously positive"
        );
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::empty())]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::Checked);
    }

    /// `dividend <op> divisor` of type `ty`, reading the divisor from `divisor_node`.
    fn arith(node_id: u32, op: ArithOp, ty: HirType, divisor_node: u32) -> HirExpr {
        node(
            node_id,
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(local_read(0, 11)),
                rhs: Box::new(local_read(1, divisor_node)),
                unified_ty: ty,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    /// `-1` is the second signed-`idiv` trap input: an interval that admits it
    /// is not a proof that the divisor is `>= 1`, even though its floor is near zero.
    #[test]
    fn test_positive_range_interval_reaching_minus_one_keeps_the_guard() {
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(-1, 100))]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::Checked);
    }

    /// The floor is inclusive: a divisor proven exactly `1` is positive.
    #[test]
    fn test_positive_range_single_point_one_stamps_the_node() {
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(1, 1))]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::ProvenPositiveDivisor);
    }

    #[test]
    fn test_positive_range_negative_divisor_keeps_the_guard() {
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(-5, -1))]);
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::Checked);
    }

    /// The remainder traps on the same two inputs as the quotient, so `Mod` is a
    /// guard site with the same proof.
    #[test]
    fn test_positive_range_mod_with_a_proven_divisor_stamps_the_node() {
        let mut p = program_with_div(
            arith(10, ArithOp::Mod, HirType::I64, 12),
            vec![(12, Interval::range(1, 100))],
        );
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::ProvenPositiveDivisor);
    }

    /// Only an integer division traps on zero or `INT_MIN / -1`; a float one with a
    /// proven divisor keeps the plan it was given.
    #[test]
    fn test_positive_range_float_division_keeps_the_guard() {
        let mut p = program_with_div(
            arith(10, ArithOp::Div, HirType::F64, 12),
            vec![(12, Interval::range(1, 100))],
        );
        run(&mut p);
        assert_eq!(first_div_guard(&p), DivGuard::Checked);
    }
}

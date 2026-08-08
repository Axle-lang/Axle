//! Variable-divisor guard elision — extend `HirProgram::div_guard_safe` with
//! every signed `Div` / `Mod` whose divisor is proven `>= 1` by the
//! two's-complement-aware value-range analysis.
//!
//! # Why this is the sound recovery of the variable-divisor case
//!
//! [`super::div_guard`] only proves a **literal** divisor `>= 1`. Its module
//! doc spells out why a *variable* divisor cannot be trusted from surface
//! arithmetic alone — a "monotone" local (`let d = 1; d += C`) can wrap
//! two's-complement past `INT_MAX` back to `0` / `-1`, exactly the values the
//! elided guard protects against — and names the fix:
//!
//! > Proving a variable divisor positive soundly requires the
//! > two's-complement-aware value-range analysis (`hir_analyses::range`),
//! > which bounds the divisor's interval within its type; wiring that into
//! > this stamp is the sound way to recover the variable-divisor case.
//!
//! This pass is that wiring. [`super::range`] runs first and drains, for every
//! `Div` / `Mod` site whose operands it proved non-negative, the divisor's
//! converged [`Interval`](axle_sema_kernel::interval::Interval) into
//! [`HirProgram::nonneg_values`] (keyed by the divisor node's id). That
//! interval is already confined to the divisor's two's-complement value range
//! by the range engine's widening, so an interval it reports with `lo >= 1`
//! (`Interval::is_positive`) genuinely excludes both `0` and `-1` — the two
//! signed-`idiv` trap inputs — and the guard is dead.
//!
//! A positive divisor makes the whole signed guard impossible at once
//! (`divisor == 0` AND `divisor == -1 && dividend == INT_MIN`), so codegen
//! (`ops::arith`) drops it off the `idiv`'s critical path. The codegen read is
//! unchanged: `arith.rs` already tests `div_guard_safe.contains(node_id)`;
//! this pass only ever **adds** to that set.
//!
//! # Ordering
//!
//! Runs after both [`super::div_guard`] (which *creates* `div_guard_safe`,
//! overwriting it — so we must extend it afterwards) and [`super::range`]
//! (which fills `nonneg_values`). Both are named in the schedule `requires`.
//!
//! No `AnalysesRun` bit — it only ever adds a proven-safe node, so an un-run
//! pass leaves the strict literal-divisor set untouched (correct, just less
//! elision), like [`super::div_guard`] / [`super::range`].

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{ArithOp, HirExpr, HirExprKind, HirNodeId, HirProgram};
use std::collections::HashMap;

use axle_sema_kernel::interval::Interval;

/// Entry point — add to `program.div_guard_safe` every `Div` / `Mod` node
/// whose divisor `range` proved `>= 1`. Reads `program.nonneg_values`
/// (filled by [`super::range`]); never re-derives an interval.
pub(crate) fn run(program: &mut HirProgram) {
    // Collect first (immutable read of `nonneg_values`), then extend the
    // sibling `div_guard_safe` field — two disjoint borrows of `program`.
    let mut collector = PositiveDivisorCollector {
        nonneg_values: &program.nonneg_values,
        safe: Vec::new(),
    };
    for f in program.iter_user_functions() {
        collector.visit_block(&f.body);
    }
    let safe = collector.safe;
    program.div_guard_safe.extend(safe);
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
    fn divisor_is_positive(&self, node: HirNodeId) -> bool {
        self.nonneg_values
            .get(&node)
            .copied()
            .is_some_and(Interval::is_positive)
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
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirArithBinary, HirBlock, HirExpr, HirFunction, HirNodeId, HirStmt, HirStmtKind, HirType,
        LocalId, ScalarSignedness,
    };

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
        // joins `div_guard_safe`.
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(1, 100))]);
        run(&mut p);
        assert!(p.div_guard_safe.contains(&HirNodeId::new(10)));
    }

    #[test]
    fn test_nonneg_but_zero_possible_divisor_keeps_guard() {
        // `d ∈ [0, 100]` is non-negative but NOT `>= 1`: a zero divisor is
        // still possible, so the divide-by-zero guard must stay.
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(0, 100))]);
        run(&mut p);
        assert!(!p.div_guard_safe.contains(&HirNodeId::new(10)));
    }

    #[test]
    fn test_untracked_divisor_keeps_guard() {
        // No `nonneg_values` entry for the divisor → nothing proven → guard
        // stays. (`range` did not converge a bound for `d`.)
        let mut p = program_with_div(div(10, 11, 12), vec![]);
        run(&mut p);
        assert!(!p.div_guard_safe.contains(&HirNodeId::new(10)));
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
            }),
        );
        let mut p = program_with_div(add, vec![(12, Interval::range(1, 100))]);
        run(&mut p);
        assert!(!p.div_guard_safe.contains(&HirNodeId::new(10)));
    }

    #[test]
    fn test_run_extends_rather_than_overwrites_existing_set() {
        // A literal-divisor entry `div_guard` already placed survives this
        // pass — `run` only ever adds.
        let mut p = program_with_div(div(10, 11, 12), vec![(12, Interval::range(1, 100))]);
        p.div_guard_safe.insert(HirNodeId::new(99));
        run(&mut p);
        assert!(p.div_guard_safe.contains(&HirNodeId::new(99)));
        assert!(p.div_guard_safe.contains(&HirNodeId::new(10)));
    }
}

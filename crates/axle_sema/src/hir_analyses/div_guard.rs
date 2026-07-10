//! Signed div/mod UB-guard elision analysis — populate
//! `HirProgram::div_guard_safe` with the `ArithBinary` `Div` / `Mod`
//! nodes whose divisor is provably `>= 1`.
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

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{ArithOp, HirExpr, HirExprKind, HirNodeId, HirProgram};
use std::collections::HashSet;

/// Entry point — stamp `program.div_guard_safe` for every function.
/// Idempotent: the set is rebuilt from scratch each run.
pub(crate) fn compute(program: &mut HirProgram) {
    let mut safe: HashSet<HirNodeId> = HashSet::new();
    for f in program.iter_user_functions() {
        let mut stamper = DivGuardStamper { safe: &mut safe };
        stamper.visit_block(&f.body);
    }
    program.div_guard_safe = safe;
}

/// Stamp every signed `Div` / `Mod` node whose divisor is a positive
/// integer literal.
struct DivGuardStamper<'a> {
    safe: &'a mut HashSet<HirNodeId>,
}

impl HirVisit for DivGuardStamper<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::ArithBinary(a) = &expr.kind {
            // The signed UB guard only fires on integer `Div` / `Mod`, so
            // gate the stamp on the same shape; `expr.ty` is the result
            // type (every Axle scalar integer is signed today).
            if matches!(a.op, ArithOp::Div | ArithOp::Mod)
                && expr.ty.is_integer()
                && a.rhs.as_int_literal().is_some_and(|n| n >= 1)
            {
                self.safe.insert(expr.id);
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

    fn int_lit(id: u32, n: i64) -> HirExpr {
        node(id, HirType::I64, HirExprKind::IntLiteral(n))
    }

    fn div_mod(id: u32, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            id,
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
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
        let mut p = HirProgram::new();
        p.push_function(f);
        compute(&mut p);
        p.div_guard_safe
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
}

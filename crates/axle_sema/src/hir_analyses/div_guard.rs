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
//! The divisor of a signed `Div` / `Mod` is accepted as `>= 1` when:
//!   * it is a positive integer literal (`>= 1`), OR
//!   * it is a `Local(id)` proven **positive-monotone**: the local's
//!     `let` init is an integer literal `>= 1`, AND every write to it in
//!     the function is a non-negative monotone add — `local = local + C` /
//!     `local += C` / `local++` with `C` a non-negative integer literal.
//!     Any other write (a bare re-assign, a decrement, a subtract, an
//!     `&local` address-take that could alias a mutation) demotes the
//!     local, so its guard stays.
//!
//! Absence of proof keeps the guard: an un-run pass leaves the set empty
//! and every guard is emitted, which is correct (just unoptimised). A
//! wider proof (value-flow, for-of induction, positive arithmetic trees)
//! is out of scope for this single-pass approximation, matching the
//! discipline of the sibling `index_signedness` non-negativity pass.

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, CompoundOp, HirExpr, HirExprKind, HirFunction, HirLValue, HirNodeId, HirProgram,
    HirStmt, HirStmtKind, IncDecOp, LocalId,
};
use std::collections::HashSet;

/// Entry point — stamp `program.div_guard_safe` for every function.
/// Idempotent: the set is rebuilt from scratch each run.
pub(crate) fn compute(program: &mut HirProgram) {
    let mut safe: HashSet<HirNodeId> = HashSet::new();
    for f in program.iter_user_functions() {
        let positive = provably_positive_locals(f);
        let mut stamper = DivGuardStamper {
            positive: &positive,
            safe: &mut safe,
        };
        stamper.visit_block(&f.body);
    }
    program.div_guard_safe = safe;
}

/// The set of locals in `f` proven positive-monotone (init literal
/// `>= 1`, every write a non-negative monotone add). A single walk
/// collects the positive-init candidates and the disqualifying writes;
/// the proven set is `positive_init` minus `disqualified`.
fn provably_positive_locals(f: &HirFunction) -> HashSet<LocalId> {
    let mut collector = LocalPositivityCollector {
        positive_init: HashSet::new(),
        disqualified: HashSet::new(),
    };
    collector.visit_block(&f.body);
    collector
        .positive_init
        .into_iter()
        .filter(|id| !collector.disqualified.contains(id))
        .collect()
}

/// First pass: gather locals initialised to a positive literal and
/// locals whose writes break the monotone-add invariant.
struct LocalPositivityCollector {
    positive_init: HashSet<LocalId>,
    disqualified: HashSet<LocalId>,
}

impl HirVisit for LocalPositivityCollector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if decl
                .init
                .as_ref()
                .and_then(HirExpr::as_int_literal)
                .is_some_and(|n| n >= 1)
            {
                self.positive_init.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.classify_write(expr);
        walk_hir_expr(self, expr);
    }
}

impl LocalPositivityCollector {
    /// Disqualify a local written in any shape other than a non-negative
    /// monotone add, or whose address is taken.
    fn classify_write(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => {
                if let HirLValue::Local(id) = a.target {
                    if !is_monotone_add_of(id, &a.value) {
                        self.disqualified.insert(id);
                    }
                }
            }
            HirExprKind::Compound(c) => {
                if let HirLValue::Local(id) = c.target {
                    if !is_nonneg_add_compound(c.op, &c.value) {
                        self.disqualified.insert(id);
                    }
                }
            }
            HirExprKind::IncDec(d) => {
                if let HirLValue::Local(id) = d.target {
                    // `++x` / `x++` is `+= 1` (monotone); a decrement lowers
                    // the value and breaks the `>= init` invariant.
                    if !matches!(d.op, IncDecOp::PreInc | IncDecOp::PostInc) {
                        self.disqualified.insert(id);
                    }
                }
            }
            // Taking the address of a local opens a mutation channel this
            // value-blind pass cannot follow, so it must demote the local.
            HirExprKind::AddrOf(inner) => {
                if let HirExprKind::Local(id) = inner.kind {
                    self.disqualified.insert(id);
                }
            }
            _ => {}
        }
    }
}

/// `true` when `value` is `local + C` / `C + local` (same `id`) with `C`
/// a non-negative integer literal — the re-assign monotone-add form.
fn is_monotone_add_of(id: LocalId, value: &HirExpr) -> bool {
    let HirExprKind::ArithBinary(a) = &value.kind else {
        return false;
    };
    if a.op != ArithOp::Add {
        return false;
    }
    (is_local(&a.lhs, id) && is_nonneg_literal(&a.rhs))
        || (is_local(&a.rhs, id) && is_nonneg_literal(&a.lhs))
}

/// `true` when a compound assign is `+= C` with `C` a non-negative
/// integer literal — the monotone-add form for `local <op>= value`.
fn is_nonneg_add_compound(op: CompoundOp, value: &HirExpr) -> bool {
    matches!(op, CompoundOp::Arith(ArithOp::Add)) && is_nonneg_literal(value)
}

/// `true` when `expr` is a read of local `id`.
fn is_local(expr: &HirExpr, id: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(l) if *l == id)
}

/// `true` when `expr` is an integer literal `>= 0`.
fn is_nonneg_literal(expr: &HirExpr) -> bool {
    expr.as_int_literal().is_some_and(|n| n >= 0)
}

/// Second pass: stamp every signed `Div` / `Mod` node whose divisor is
/// proven `>= 1` (positive literal, or a positive-monotone local).
struct DivGuardStamper<'a> {
    positive: &'a HashSet<LocalId>,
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
                && self.divisor_is_positive(&a.rhs)
            {
                self.safe.insert(expr.id);
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl DivGuardStamper<'_> {
    /// `true` when the divisor `rhs` is proven `>= 1`: a positive integer
    /// literal, or a local in the positive-monotone set.
    fn divisor_is_positive(&self, rhs: &HirExpr) -> bool {
        if rhs.as_int_literal().is_some_and(|n| n >= 1) {
            return true;
        }
        matches!(&rhs.kind, HirExprKind::Local(id) if self.positive.contains(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirArithBinary, HirAssignExpr, HirBlock, HirCompoundExpr, HirExpr, HirFunction, HirNodeId,
        HirStmt, HirStmtKind, HirType, HirVariableDecl, ScalarSignedness,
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
        // A literal `0` divisor is not `>= 1`; the guard must survive
        // (sema rejects a literal-zero divisor elsewhere, but the proof
        // here refuses it independently).
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 0));
        let f = fn_with(vec![HirStmt::new(
            HirStmtKind::Return(Some(div)),
            Span::dummy(),
        )]);
        assert!(run(f).is_empty());
    }

    #[test]
    fn test_div_monotone_local_divisor_is_stamped() {
        // let d = 2; d += 3; return n % d;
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
        assert!(run(f).contains(&HirNodeId::new(10)));
    }

    #[test]
    fn test_div_reassigned_local_divisor_is_not_stamped() {
        // let d = 2; d = -1; return n % d;  → bare re-assign demotes d.
        let decl = var_decl(0, Some(int_lit(1, 2)));
        let assign = node(
            20,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(int_lit(21, -1)),
            }),
        );
        let div = div_mod(
            10,
            ArithOp::Div,
            int_lit(2, 100),
            node(3, HirType::I64, HirExprKind::Local(LocalId::new(0))),
        );
        let f = fn_with(vec![
            decl,
            HirStmt::new(HirStmtKind::Expression(assign), Span::dummy()),
            HirStmt::new(HirStmtKind::Return(Some(div)), Span::dummy()),
        ]);
        assert!(run(f).is_empty());
    }

    #[test]
    fn test_div_local_without_positive_init_is_not_stamped() {
        // let d = 0; return n % d;  → init not `>= 1`.
        let decl = var_decl(0, Some(int_lit(1, 0)));
        let div = div_mod(
            10,
            ArithOp::Mod,
            int_lit(2, 100),
            node(3, HirType::I64, HirExprKind::Local(LocalId::new(0))),
        );
        let f = fn_with(vec![
            decl,
            HirStmt::new(HirStmtKind::Return(Some(div)), Span::dummy()),
        ]);
        assert!(run(f).is_empty());
    }
}

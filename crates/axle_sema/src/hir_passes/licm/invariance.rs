//! Loop-invariance analysis for LICM.
//!
//! Two questions, answered over a loop body: which locals / params does
//! the body *change or own* (so a value built from them is not invariant)
//! — [`collect`] — and is a given initialiser a pure, non-trapping
//! arithmetic tree whose operands all come from **outside** the loop —
//! [`is_hoistable_init`] + [`operands_all_external`].

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, HirBlock, HirExpr, HirExprKind, HirForPattern, HirStmt, HirStmtKind, LocalId, ParamId,
};

use axle_hir::record_binding_write;

/// The locals / params a loop body reassigns or address-takes, plus the
/// locals it declares. A value is loop-invariant-from-outside only if it
/// reads none of these (nor the induction local, folded in by the caller).
#[derive(Default)]
pub(super) struct LoopDeps {
    pub mutated_locals: HashSet<LocalId>,
    pub mutated_params: HashSet<ParamId>,
    pub body_decls: HashSet<LocalId>,
}

/// Collect the dependency sets for `body` (descends into nested blocks /
/// loops so a write buried in an inner scope is still seen).
pub(super) fn collect(body: &HirBlock) -> LoopDeps {
    let mut c = Collector {
        deps: LoopDeps::default(),
    };
    c.visit_block(body);
    c.deps
}

struct Collector {
    deps: LoopDeps,
}

impl HirVisit for Collector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(vd) = &stmt.kind {
            self.deps.body_decls.insert(vd.local);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        record_binding_write(
            expr,
            &mut self.deps.mutated_locals,
            &mut self.deps.mutated_params,
        );
        walk_hir_expr(self, expr);
    }
}

/// Fold the writes performed by a standalone expression into `deps`.
///
/// A C-style `for`'s `update` slot (`i = i + 1`, `i++`) reassigns the
/// induction counter — and may write more — but lives outside
/// `body.stmts`, so [`collect`] never sees it. This applies the same
/// `record_binding_write` rule the body walk uses, so the caller can fold
/// the update's writes in before partitioning the body.
pub(super) fn add_expr_writes(expr: &HirExpr, deps: &mut LoopDeps) {
    let mut w = ExprWrites { deps };
    w.visit_expr(expr);
}

struct ExprWrites<'a> {
    deps: &'a mut LoopDeps,
}

impl HirVisit for ExprWrites<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        record_binding_write(
            expr,
            &mut self.deps.mutated_locals,
            &mut self.deps.mutated_params,
        );
        walk_hir_expr(self, expr);
    }
}

/// Fold a `for-of` induction pattern's bound local(s) into the loop's
/// variant set — they change every iteration. Takes the whole
/// [`LoopDeps`] carrier (not its `mutated_locals` field) so the
/// "an induction is a variant local" decision lives entirely here,
/// not split across the caller in `mod.rs`.
pub(super) fn add_induction(pattern: &HirForPattern, deps: &mut LoopDeps) {
    match pattern {
        HirForPattern::Identifier(l) => {
            deps.mutated_locals.insert(*l);
        }
        HirForPattern::Destructure(locals) => deps.mutated_locals.extend(locals.iter().copied()),
    }
}

/// `true` when `e` is a non-trivial, side-effect-free arithmetic tree
/// safe to hoist out of a loop: it computes (has an operator at the
/// root), reads no memory (`is_pure_arith_leaf`), and cannot trap — a
/// `Div` / `Mod` whose divisor might be `0` or `-1` is excluded so
/// hoisting never moves a trap ahead of a guard or into a zero-trip loop.
///
/// Integer overflow safety: `Add` / `Sub` / `Mul` are treated as
/// non-trapping because Axle lowers them to plain LLVM `add` / `sub` /
/// `mul` (2's-complement wraparound, no `nsw`/`nuw` — see
/// `axle_codegen::hir_codegen::ops::arith`). Hoisting one ahead of a
/// possibly-zero-trip loop therefore only changes *when* a bit-identical
/// wrapped value is computed, never *whether* it traps. If Axle ever
/// gains a trapping / checked-arithmetic mode, this predicate must add an
/// "operands provably in range, or arithmetic is wrapping" condition,
/// exactly as it already special-cases `Div` / `Mod`.
pub(super) fn is_hoistable_init(e: &HirExpr) -> bool {
    e.trivial_leaf_children().is_some_and(|c| !c.is_empty())
        && e.is_pure_arith_leaf()
        && !contains_trapping_div_mod(e)
}

fn contains_trapping_div_mod(e: &HirExpr) -> bool {
    if let HirExprKind::ArithBinary(ab) = &e.kind {
        if matches!(ab.op, ArithOp::Div | ArithOp::Mod) && !divisor_cannot_trap(&ab.rhs) {
            return true;
        }
    }
    e.trivial_leaf_children()
        .into_iter()
        .flatten()
        .any(contains_trapping_div_mod)
}

/// The only integer divisors codegen guards against are `0` (division by
/// zero) and `-1` (which pairs with `INT_MIN` to overflow the quotient).
/// Any other integer *literal* divisor makes the operation total, so
/// hoisting it out of a possibly-zero-trip loop cannot move a trap. A
/// non-literal divisor, and every float divisor (`as_int_literal` refuses
/// them), stays behind the conservative rejection.
fn divisor_cannot_trap(rhs: &HirExpr) -> bool {
    matches!(rhs.as_int_literal(), Some(v) if v != 0 && v != -1)
}

/// `true` when `e` only reads memory and computes something — the wider
/// surface a *load* hoist needs. `obj.scale`, `arr[k]`, `*p`, `x as f64`
/// all qualify, as do arithmetic trees built from them.
///
/// This says nothing about whether the loop *writes* the memory `e` reads;
/// [`body_writes_memory`] answers that, and the caller must consult it.
/// It does exclude a trapping `Div` / `Mod`, for the same reason as
/// [`is_hoistable_init`].
pub(super) fn is_hoistable_load(e: &HirExpr) -> bool {
    e.is_read_only_expr() && computes_something(e) && !contains_trapping_div_mod(e)
}

/// `true` when `e` is more than a bare leaf. A `let x = y` or `let x = 3`
/// costs nothing to keep in the loop, and hoisting it only churns the HIR.
fn computes_something(e: &HirExpr) -> bool {
    match e.trivial_leaf_children() {
        // An arithmetic node: it computes iff it has operands.
        Some(children) => !children.is_empty(),
        // Outside the arithmetic whitelist — a load, a cast. It computes.
        None => true,
    }
}

/// `true` when the loop body can write memory that a hoisted load might
/// read, or hand its address to something that can.
///
/// `record_binding_write` — the analysis behind `LoopDeps` — deliberately
/// ignores writes *through* a binding: `obj.f = …`, `arr[i] = …`, `*p = …`
/// never enter `mutated_locals`. So a load hoist cannot lean on it. This
/// is the sub-approximation that replaces the alias analysis Axle does not
/// have: refuse the hoist whenever the body holds a store to a place, a
/// call (which may write through any pointer it was handed), an `&x` whose
/// address may be written through, or an allocation (whose constructor
/// runs arbitrary code).
///
/// Coarse on purpose. The cost of a false `true` is a missed hoist; the
/// cost of a false `false` is reading a stale value.
pub(super) fn body_writes_memory(body: &HirBlock) -> bool {
    let mut f = MemoryWriteFinder { found: false };
    f.visit_block(body);
    f.found
}

/// `true` when a standalone expression can write memory a hoisted load
/// might read — the per-expression sibling of [`body_writes_memory`],
/// sharing its [`MemoryWriteFinder`]. Used for a C-style `for`'s `update`
/// slot, which sits outside `body.stmts` yet may store through a place or
/// call before the next iteration.
pub(super) fn expr_writes_memory(expr: &HirExpr) -> bool {
    let mut f = MemoryWriteFinder { found: false };
    f.visit_expr(expr);
    f.found
}

struct MemoryWriteFinder {
    found: bool,
}

impl MemoryWriteFinder {
    fn is_place(lvalue: &axle_hir::HirLValue) -> bool {
        matches!(
            lvalue,
            axle_hir::HirLValue::Field { .. }
                | axle_hir::HirLValue::Index { .. }
                | axle_hir::HirLValue::Deref(_)
        )
    }
}

impl HirVisit for MemoryWriteFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        self.found = match &expr.kind {
            HirExprKind::Assign(a) => Self::is_place(&a.target),
            HirExprKind::Compound(c) => Self::is_place(&c.target),
            HirExprKind::IncDec(d) => Self::is_place(&d.target),
            // A call may write through any pointer reachable from its
            // arguments, or through a global. An `&x` lets someone else do
            // the same. An allocation runs a constructor.
            HirExprKind::Call(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_) => true,
            _ => false,
        };
        if self.found {
            return;
        }
        walk_hir_expr(self, expr);
    }
}

/// `true` when every `Local` / `Param` leaf of `e` is defined outside the
/// loop — none is reassigned, address-taken, declared in the body, or the
/// induction (all gathered in `deps`). Such an `e` evaluates to the same
/// value every iteration.
pub(super) fn operands_all_external(e: &HirExpr, deps: &LoopDeps) -> bool {
    let mut chk = ExternalCheck { deps, ok: true };
    chk.visit_expr(e);
    chk.ok
}

struct ExternalCheck<'a> {
    deps: &'a LoopDeps,
    ok: bool,
}

impl HirVisit for ExternalCheck<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(l)
                if self.deps.mutated_locals.contains(l) || self.deps.body_decls.contains(l) =>
            {
                self.ok = false;
            }
            HirExprKind::Param(p) if self.deps.mutated_params.contains(p) => {
                self.ok = false;
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirNodeId, HirType};

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                signedness: axle_hir::ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
            }),
        )
    }

    #[test]
    fn test_is_hoistable_init_accepts_pure_mul() {
        assert!(is_hoistable_init(&arith(ArithOp::Mul, local(0), local(1))));
    }

    #[test]
    fn test_is_hoistable_init_rejects_bare_leaf() {
        assert!(!is_hoistable_init(&local(0)));
    }

    #[test]
    fn test_is_hoistable_init_rejects_div_mod() {
        assert!(!is_hoistable_init(&arith(ArithOp::Div, local(0), local(1))));
        assert!(!is_hoistable_init(&arith(ArithOp::Mod, local(0), local(1))));
        // ...even when the trap op is nested under a safe one.
        let nested = arith(
            ArithOp::Add,
            local(0),
            arith(ArithOp::Div, local(1), local(2)),
        );
        assert!(!is_hoistable_init(&nested));
    }

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    /// A literal divisor outside `{0, -1}` makes the division total, so
    /// hoisting it cannot move a trap.
    #[test]
    fn test_is_hoistable_init_accepts_literal_divisor() {
        assert!(is_hoistable_init(&arith(ArithOp::Div, local(0), lit(8))));
        assert!(is_hoistable_init(&arith(ArithOp::Mod, local(0), lit(256))));
        assert!(is_hoistable_init(&arith(ArithOp::Div, local(0), lit(-2))));
    }

    #[test]
    fn test_is_hoistable_init_rejects_zero_and_minus_one_divisors() {
        // Divide by zero aborts.
        assert!(!is_hoistable_init(&arith(ArithOp::Div, local(0), lit(0))));
        // `INT_MIN / -1` overflows the quotient — codegen guards it.
        assert!(!is_hoistable_init(&arith(ArithOp::Div, local(0), lit(-1))));
        assert!(!is_hoistable_init(&arith(ArithOp::Mod, local(0), lit(-1))));
    }

    #[test]
    fn test_operands_all_external_false_when_operand_mutated() {
        let mut deps = LoopDeps::default();
        deps.mutated_locals.insert(LocalId::new(1));
        let e = arith(ArithOp::Add, local(0), local(1));
        assert!(!operands_all_external(&e, &deps));
    }

    #[test]
    fn test_operands_all_external_false_when_operand_body_declared() {
        let mut deps = LoopDeps::default();
        deps.body_decls.insert(LocalId::new(0));
        let e = arith(ArithOp::Add, local(0), local(1));
        assert!(!operands_all_external(&e, &deps));
    }

    #[test]
    fn test_operands_all_external_true_for_outside_locals() {
        let deps = LoopDeps::default();
        let e = arith(ArithOp::Mul, local(7), local(8));
        assert!(operands_all_external(&e, &deps));
    }

    #[test]
    fn test_add_induction_identifier_marks_local_variant() {
        // A `for x of ..` induction `x` must land in the variant set, so an
        // init reading `x` is never treated as loop-invariant.
        let mut deps = LoopDeps::default();
        add_induction(&HirForPattern::Identifier(LocalId::new(4)), &mut deps);
        assert!(deps.mutated_locals.contains(&LocalId::new(4)));
        // An init built from the induction is therefore not external.
        let e = arith(ArithOp::Add, local(4), local(9));
        assert!(!operands_all_external(&e, &deps));
    }

    fn assign(id: u32, value: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target: axle_hir::HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        )
    }

    #[test]
    fn test_add_expr_writes_records_reassigned_local() {
        // A `for` update `i = i + 1` reassigns `i`; folding it into the
        // deps marks `i` variant so an init reading it can't hoist.
        let mut deps = LoopDeps::default();
        add_expr_writes(
            &assign(4, arith(ArithOp::Add, local(4), local(9))),
            &mut deps,
        );
        assert!(deps.mutated_locals.contains(&LocalId::new(4)));
        let reads_i = arith(ArithOp::Mul, local(4), local(7));
        assert!(!operands_all_external(&reads_i, &deps));
    }

    #[test]
    fn test_expr_writes_memory_false_for_pure_update() {
        // `i = i + 1` writes only a local binding, no memory place.
        let update = assign(4, arith(ArithOp::Add, local(4), local(9)));
        assert!(!expr_writes_memory(&update));
    }

    #[test]
    fn test_expr_writes_memory_true_for_store_through_place() {
        // `*p = v` stores through a place — a hoisted load could go stale.
        let store = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target: axle_hir::HirLValue::Deref(Box::new(local(3))),
                value: Box::new(local(2)),
            }),
        );
        assert!(expr_writes_memory(&store));
    }

    #[test]
    fn test_add_induction_destructure_marks_all_bound_locals() {
        // A `for (a, b) of ..` destructure binds two variant locals.
        let mut deps = LoopDeps::default();
        add_induction(
            &HirForPattern::Destructure(vec![LocalId::new(1), LocalId::new(2)]),
            &mut deps,
        );
        assert!(deps.mutated_locals.contains(&LocalId::new(1)));
        assert!(deps.mutated_locals.contains(&LocalId::new(2)));
        // An init reading either bound local is not external.
        let reads_b = arith(ArithOp::Mul, local(2), local(7));
        assert!(!operands_all_external(&reads_b, &deps));
    }
}

//! Loop-invariant divisor detection — stamp `HirProgram::loop_invariant_divisors`
//! with the signed integer `Div` / `Mod` nodes worth replacing by a
//! magic-multiply whose `(M, shift)` is computed once per loop.
//!
//! # Why this is a *performance* gate, not a correctness one
//!
//! Codegen lowers a stamped node to `axle_sdiv_magic(divisor)` (a pure,
//! `memory(none)` helper) followed by a multiply-shift sequence. Because the
//! helper is a pure function of the divisor, LLVM's LICM hoists it out of a
//! loop **exactly as far as the divisor is loop-invariant** — the result is
//! bit-identical to the hardware `idiv` at every hoist level, and even if the
//! divisor turns out to vary the sequence still computes the right quotient
//! (just recomputing the magic each iteration). So this analysis can never make
//! a program wrong; it only decides *where the magic pays off*:
//!
//!   * **inside a loop** — otherwise there is nothing to hoist the magic above,
//!     and the magic prep (which itself divides) is dearer than one `idiv`;
//!   * **divisor loop-invariant** — a parameter (immutable, no `HirLValue::Param`
//!     exists) or a local that is neither assigned nor address-taken inside any
//!     enclosing loop, so LICM can actually lift the prep out.
//!
//! An unstamped node keeps the hardware `idiv`; the default (empty set / un-run
//! pass) is that everywhere — correct, just the pre-existing lowering.
//!
//! The same selection is written on each node as the magic-multiply half of its
//! [`axle_hir::DivGuard`], folded into whatever the divisor-positivity passes
//! proved (`hir_analyses::div_facts`).

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, CastKind, HirBlock, HirExpr, HirExprKind, HirForPattern, HirLValue, HirProgram,
    HirStmt, HirStmtKind, HirType, LocalId, ParamId,
};

use super::div_facts::{self, GuardHalf};

/// Entry point — rebuild `program.loop_invariant_divisors` from scratch.
pub(crate) fn run(program: &mut HirProgram) {
    let mut stamped: HashSet<axle_hir::HirNodeId> = HashSet::new();
    for f in program.iter_user_functions() {
        // A binding whose address is taken anywhere in the function can be
        // mutated through the alias invisibly, so treat it as never invariant.
        let mut addr = AddrCollector {
            locals: HashSet::new(),
            params: HashSet::new(),
        };
        walk_hir_block(&mut addr, &f.body);
        let mut ctx = Ctx {
            stamped: &mut stamped,
            addr_locals: &addr.locals,
            addr_params: &addr.params,
            loop_assigned: Vec::new(),
            suppressed: HashSet::new(),
        };
        walk_hir_block(&mut ctx, &f.body);
    }
    // The same selection, written on the node as the magic-multiply half of its
    // plan. Folded into the positivity half `div_guard` / `positive_range` may
    // already have proved: invariance says nothing about the divisor's sign, so
    // assigning here would re-arm a guard a positivity proof had discharged.
    div_facts::refine(program, &stamped, GuardHalf::LoopInvariant);
    program.loop_invariant_divisors = stamped;
}

/// Collects every `LocalId` / `ParamId` whose address is taken (`&x`).
struct AddrCollector {
    locals: HashSet<LocalId>,
    params: HashSet<ParamId>,
}

impl HirVisit for AddrCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            match &inner.kind {
                HirExprKind::Local(id) => {
                    self.locals.insert(*id);
                }
                HirExprKind::Param(id) => {
                    self.params.insert(*id);
                }
                _ => {}
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Every `LocalId` a loop modifies per iteration — the set a divisor local
/// must avoid to be invariant. Collected recursively over `block` (nested
/// loops included): a local reassigned (`=` / `+=` / `++`) **or freshly
/// declared** (`let` — a new value each iteration) counts. The caller unions
/// in the loop-level writes `block` cannot see: a C-`for`'s `update` clause
/// and a `for-of`'s pattern binding.
fn assigned_locals(block: &HirBlock) -> HashSet<LocalId> {
    let mut c = AssignCollector {
        locals: HashSet::new(),
    };
    walk_hir_block(&mut c, block);
    c.locals
}

/// The `LocalId`s written by the reassignments inside a single expression —
/// used for a C-`for`'s `update` clause, which lives outside the loop body.
fn assigned_in_expr(expr: &HirExpr) -> HashSet<LocalId> {
    let mut c = AssignCollector {
        locals: HashSet::new(),
    };
    c.visit_expr(expr);
    c.locals
}

struct AssignCollector {
    locals: HashSet<LocalId>,
}

impl HirVisit for AssignCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let target = match &expr.kind {
            HirExprKind::Assign(a) => Some(&a.target),
            HirExprKind::Compound(c) => Some(&c.target),
            HirExprKind::IncDec(d) => Some(&d.target),
            _ => None,
        };
        if let Some(HirLValue::Local(id)) = target {
            self.locals.insert(*id);
        }
        walk_hir_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // A `let` inside the loop binds a *fresh* value each iteration, so its
        // local is loop-modified — a divisor read from it is never invariant.
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            self.locals.insert(d.local);
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Descent carrying the enclosing-loop context; stamps the qualifying nodes.
struct Ctx<'a> {
    stamped: &'a mut HashSet<axle_hir::HirNodeId>,
    addr_locals: &'a HashSet<LocalId>,
    addr_params: &'a HashSet<ParamId>,
    /// Assigned-locals set of each enclosing loop (innermost last). Empty ⇒
    /// not inside a loop, so nothing is stamped.
    loop_assigned: Vec<HashSet<LocalId>>,
    /// Division nodes whose result is truncated to a narrower integer (the
    /// array-index idiom) — never stamped, so the range/nonneg guard-elision
    /// path owns them. Populated when a truncating `Cast` is visited, before
    /// the walk descends into the division it wraps.
    suppressed: HashSet<axle_hir::HirNodeId>,
}

impl HirVisit for Ctx<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // On entering a loop, snapshot every local it modifies per iteration —
        // the body's writes (recursively, nested loops included) UNION the
        // loop-level writes the body cannot see: a C-`for`'s `update` clause
        // (the induction step, a sibling of `body`) and a `for-of`'s pattern
        // binding (rebound each iteration). Missing any of these would leave a
        // genuinely loop-*variant* divisor looking invariant → stamped → a
        // per-iteration call to the magic prep, far slower than the `idiv`.
        let modified = match &stmt.kind {
            HirStmtKind::While(w) => Some(assigned_locals(&w.body)),
            HirStmtKind::DoWhile(dw) => Some(assigned_locals(&dw.body)),
            HirStmtKind::ForLoop(fl) => {
                let mut m = assigned_locals(&fl.body);
                if let Some(update) = &fl.update {
                    m.extend(assigned_in_expr(update));
                }
                Some(m)
            }
            HirStmtKind::ForOf(fo) => {
                let mut m = assigned_locals(&fo.body);
                match &fo.pattern {
                    HirForPattern::Identifier(id) => {
                        m.insert(*id);
                    }
                    HirForPattern::Destructure(ids) => m.extend(ids.iter().copied()),
                }
                Some(m)
            }
            _ => None,
        };
        match modified {
            Some(m) => {
                self.loop_assigned.push(m);
                walk_hir_stmt(self, stmt);
                self.loop_assigned.pop();
            }
            None => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // A signed `i64` Div/Mod inside a loop whose divisor is loop-invariant.
        if let HirExprKind::ArithBinary(a) = &expr.kind {
            if matches!(a.op, ArithOp::Div | ArithOp::Mod)
                && matches!(expr.ty, HirType::I64)
                && !self.loop_assigned.is_empty()
                && !self.suppressed.contains(&expr.id)
                && self.divisor_is_loop_invariant(&a.rhs)
            {
                self.stamped.insert(expr.id);
            }
        }
        // A division whose result is immediately truncated to a narrower integer
        // is the array-index idiom (`arr.get((v % len) as i32)`): its result is
        // proven non-negative by `hir_analyses::range`, which lowers it to
        // `udiv`/`urem` and emits the `assume(idx >= 0)` that folds the
        // downstream bounds-check / nullable guard. The magic path's
        // divisor-eligibility branch would break that fold, so leave such a
        // division to the range path (un-stamp it). The magic targets a
        // full-width division used as a *value*, where `sdiv` is the tier LLVM
        // never strength-reduces on its own.
        if let HirExprKind::Cast(c) = &expr.kind {
            if c.kind == CastKind::IntTruncation {
                if let HirExprKind::ArithBinary(inner) = &c.expr.kind {
                    if matches!(inner.op, ArithOp::Div | ArithOp::Mod) {
                        // The walk visits this `Cast` before descending into the
                        // division, so recording it now suppresses the later stamp.
                        self.suppressed.insert(c.expr.id);
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl Ctx<'_> {
    /// The divisor is loop-invariant when it reads a parameter (immutable) or a
    /// local that is neither address-taken nor assigned in any enclosing loop.
    fn divisor_is_loop_invariant(&self, divisor: &HirExpr) -> bool {
        match &divisor.kind {
            HirExprKind::Param(pid) => !self.addr_params.contains(pid),
            HirExprKind::Local(lid) => {
                !self.addr_locals.contains(lid)
                    && !self.loop_assigned.iter().any(|s| s.contains(lid))
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        visitor, DivGuard, HirArithBinary, HirFunction, HirLoopMeta, HirNodeId, HirWhileStmt,
        PassId, Reason, ScalarSignedness, Stamped,
    };

    use super::*;

    fn node(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
    }

    /// `100 / <divisor>` at node `id`, typed `i64` — the shape the pass gates
    /// on.
    fn div(id: u32, divisor: HirExpr) -> HirExpr {
        node(
            id,
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Div,
                lhs: Box::new(node(id + 100, HirType::I64, HirExprKind::IntLiteral(100))),
                rhs: Box::new(divisor),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    /// `while (true) { <expr>; }` — the enclosing loop the magic prep is hoisted
    /// out of; without one nothing is ever stamped.
    fn while_true(expr: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: node(999, HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Expression(expr), Span::dummy())],
                    Span::dummy(),
                ),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        )
    }

    fn program_with(stmts: Vec<HirStmt>) -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(stmts, Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        });
        p
    }

    /// The plan carried by the division at `id`, searched over the whole
    /// program.
    fn guard_of(p: &HirProgram, id: HirNodeId) -> DivGuard {
        struct C {
            want: HirNodeId,
            found: Option<DivGuard>,
        }
        impl HirVisit for C {
            fn visit_expr(&mut self, e: &HirExpr) {
                if e.id == self.want {
                    if let HirExprKind::ArithBinary(a) = &e.kind {
                        self.found = Some(*a.div_facts().guard);
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut c = C {
            want: id,
            found: None,
        };
        for f in &p.functions {
            c.visit_block(&f.body);
        }
        c.found
            .expect("the fixture division is reachable from the body")
    }

    /// The node and the table must name the same division: that equality is
    /// what lets a reader consult the node alone.
    #[test]
    fn test_loop_invariant_divisor_node_plan_agrees_with_the_table() {
        let divisor = node(2, HirType::I64, HirExprKind::Param(ParamId::new(0)));
        let mut p = program_with(vec![while_true(div(10, divisor))]);
        run(&mut p);
        assert!(p.loop_invariant_divisors.contains(&HirNodeId::new(10)));
        assert_eq!(
            guard_of(&p, HirNodeId::new(10)),
            DivGuard::MagicMultiplyInvariant
        );
    }

    /// A division outside any loop has nothing to hoist the magic prep above,
    /// so neither the table nor the node claims anything.
    #[test]
    fn test_loop_invariant_divisor_outside_a_loop_keeps_the_default_on_the_node() {
        let divisor = node(2, HirType::I64, HirExprKind::Param(ParamId::new(0)));
        let mut p = program_with(vec![HirStmt::new(
            HirStmtKind::Expression(div(10, divisor)),
            Span::dummy(),
        )]);
        run(&mut p);
        assert!(p.loop_invariant_divisors.is_empty());
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// The two halves compose instead of overwriting: a divisor already proven
    /// `>= 1` must come out of this pass with the guard still discharged. An
    /// assigning writer would re-arm a dead guard here and cost the elision.
    #[test]
    fn test_loop_invariant_divisor_keeps_a_proven_positive_half() {
        let divisor = node(2, HirType::I64, HirExprKind::Param(ParamId::new(0)));
        let mut p = program_with(vec![while_true(div(10, divisor))]);
        // Stand in for `div_guard` / `positive_range` having already spoken.
        for f in p.iter_user_functions_mut() {
            use axle_hir::visitor::HirVisitMut;
            let mut w = Seed {
                want: HirNodeId::new(10),
            };
            w.visit_block(&mut f.body);
        }
        run(&mut p);
        assert_eq!(
            guard_of(&p, HirNodeId::new(10)),
            DivGuard::MagicMultiplyProvenPositive
        );
    }

    /// Writes the proven-positive half onto one node, standing in for the
    /// divisor-positivity passes that run earlier in the schedule.
    struct Seed {
        want: HirNodeId,
    }

    impl axle_hir::visitor::HirVisitMut for Seed {
        fn visit_expr(&mut self, e: &mut HirExpr) {
            if e.id == self.want {
                if let HirExprKind::ArithBinary(a) = &mut e.kind {
                    a.div_mut().guard = Stamped::new(
                        DivGuard::ProvenPositiveDivisor,
                        PassId::DivGuard,
                        Reason::ProvenPositiveDivisorRange,
                    );
                }
            }
            visitor::walk_hir_expr_mut(self, e);
        }
    }
}

//! Loop-invariant divisor detection — stamp the signed 64-bit `Div` / `Mod`
//! nodes worth replacing by a magic-multiply whose `(M, shift)` is computed once
//! per loop.
//!
//! # Why this is a *performance* gate, not a correctness one
//!
//! Codegen lowers a stamped node to `axle_sdiv_magic(divisor)` (a pure,
//! `memory(none)` helper) followed by a multiply-shift sequence. Because the
//! helper is a pure function of the divisor, LLVM's LICM hoists it out of a
//! loop **exactly as far as the divisor is loop-invariant** — the result is
//! bit-identical to the hardware `idiv` at every hoist level, and even if the
//! divisor turns out to vary the sequence still computes the right quotient
//! (just recomputing the magic each iteration).
//!
//! So this analysis can never make a program wrong; it only decides *where the
//! magic pays off*:
//!
//!   * **inside a loop** — otherwise there is nothing to hoist the magic above,
//!     and the magic prep (which itself divides) is dearer than one `idiv`;
//!   * **divisor loop-invariant** — a parameter (immutable, no [`HirLValue::Param`]
//!     exists) or a local that is neither assigned nor address-taken inside any
//!     enclosing loop, so LICM can actually lift the prep out.
//!
//! An unstamped node keeps the hardware `idiv`; the default (empty set / un-run
//! pass) is that everywhere — correct, just the pre-existing lowering.
//!
//! The same selection is written on each node as the magic-multiply half of its
//! [`axle_hir_core::verdict::DivGuard`], folded into whatever the divisor-positivity passes
//! proved (`hir_analyses::div_facts`).
//!
//! Every `_ =>` arm here is a shape recogniser answering "not this form"; none
//! dispatches over all expression kinds, so none can hide a new one.
//!
//! Every division the gate weighs files one decision-journal line: the rule that
//! earned the stamp, or the first premise it lacked ([`verdict`], [`journal`]).

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, CastKind};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirArithBinary, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::hir_analyses::div_facts::{self, GuardHalf};

use verdict::{DivisionSite, DivisorVerdict, Variance};

mod journal;
#[cfg(test)]
mod journal_tests;
mod verdict;

/// Entry point — stamp the magic-multiply half of the plan on every qualifying
/// division node.
pub(crate) fn run(program: &mut HirProgram) {
    let mut stamped: HashSet<HirNodeId> = HashSet::new();
    for f in program.iter_user_functions() {
        // A binding whose address is taken anywhere in the function can be
        // mutated through the alias invisibly, so treat it as never invariant.
        let mut addr = AddrCollector {
            locals: HashSet::new(),
            params: HashSet::new(),
        };
        walk_hir_block(&mut addr, &f.body);
        let mut ctx = Ctx {
            function: f.id,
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
}

/// Collects every [`LocalId`] / [`ParamId`] whose address is taken (`&x`).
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

/// Every [`LocalId`] a loop modifies per iteration — the set a divisor local
/// must avoid to be invariant. Collected recursively over `block` (nested
/// loops included): a local reassigned (`=` / `+=` / `++`) **or freshly
/// declared** (`let` — a new value each iteration) counts.
///
/// The caller unions in the loop-level writes `block` cannot see: a loop's test,
/// a C-`for`'s `update` clause and a `for-of`'s pattern binding.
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
    /// The function whose body is being walked, for the journal's lines.
    function: FunctionId,
    stamped: &'a mut HashSet<HirNodeId>,
    addr_locals: &'a HashSet<LocalId>,
    addr_params: &'a HashSet<ParamId>,
    /// Assigned-locals set of each enclosing loop (innermost last). Empty ⇒
    /// not inside a loop, so nothing is stamped.
    loop_assigned: Vec<HashSet<LocalId>>,
    /// Division nodes whose result is truncated to a narrower integer (the
    /// array-index idiom) — never stamped, so the range/nonneg guard-elision
    /// path owns them. Populated when a truncating `Cast` is visited, before
    /// the walk descends into the division it wraps.
    suppressed: HashSet<HirNodeId>,
}

impl HirVisit for Ctx<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // On entering a loop, snapshot every local it modifies per iteration — the
        // body's writes (nested loops included) UNION the loop-level writes the body
        // cannot see: a loop's test (`while ((d = next()) != 0)`), a C-`for`'s
        // `update` clause and a `for-of`'s pattern binding.
        // Missing one leaves a loop-*variant* divisor looking invariant and stamped.
        let modified = match &stmt.kind {
            HirStmtKind::While(w) => {
                let mut m = assigned_locals(&w.body);
                m.extend(assigned_in_expr(&w.condition));
                Some(m)
            }
            HirStmtKind::DoWhile(dw) => {
                let mut m = assigned_locals(&dw.body);
                m.extend(assigned_in_expr(&dw.condition));
                Some(m)
            }
            HirStmtKind::ForLoop(fl) => {
                let mut m = assigned_locals(&fl.body);
                if let Some(condition) = &fl.condition {
                    m.extend(assigned_in_expr(condition));
                }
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
        if let HirExprKind::ArithBinary(a) = &expr.kind {
            if self.weighs_the_magic_multiply(expr, a) {
                self.judge_division(expr.id, a);
            }
        }

        // A division immediately truncated to a narrower integer is the array-index
        // idiom (`arr.get((v % len) as i32)`): `range` lowers it to `udiv`/`urem`
        // with an `assume(idx >= 0)` that folds the guard, which the magic would break.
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
    /// A signed `i64` division or remainder inside a loop: the only shape the
    /// magic multiplier is ever weighed for.
    fn weighs_the_magic_multiply(&self, expr: &HirExpr, arith: &HirArithBinary) -> bool {
        matches!(arith.op, ArithOp::Div | ArithOp::Mod)
            && matches!(expr.ty, HirType::I64)
            && !self.loop_assigned.is_empty()
    }

    /// Reach the verdict for the division at `node`, stamp it when it is
    /// invariant, and file it either way.
    fn judge_division(&mut self, node: HirNodeId, arith: &HirArithBinary) {
        let verdict = self.verdict_of(node, &arith.rhs);
        if verdict.stamps_the_magic_multiply() {
            self.stamped.insert(node);
        }
        verdict.file(DivisionSite {
            function: self.function,
            node,
        });
    }

    /// The divisor's variance comes first, since a truncating cast does not
    /// matter to a division whose magic could not be hoisted anyway.
    fn verdict_of(&self, node: HirNodeId, divisor: &HirExpr) -> DivisorVerdict {
        if let Some(variance) = self.variance_of(divisor) {
            return DivisorVerdict::Varies(variance);
        }
        match self.suppressed.contains(&node) {
            true => DivisorVerdict::TruncatedToIndex,
            false => DivisorVerdict::Invariant,
        }
    }

    /// Why the divisor may differ between iterations, or `None` when it reads a
    /// parameter (immutable) or a local that is neither address-taken nor
    /// assigned in any enclosing loop.
    fn variance_of(&self, divisor: &HirExpr) -> Option<Variance> {
        match &divisor.kind {
            HirExprKind::Param(pid) => self
                .addr_params
                .contains(pid)
                .then_some(Variance::AddressTaken),
            HirExprKind::Local(lid) => {
                let address_taken = self.addr_locals.contains(lid);
                let assigned = self.loop_assigned.iter().any(|s| s.contains(lid));
                match (address_taken, assigned) {
                    (true, _) => Some(Variance::AddressTaken),
                    (false, true) => Some(Variance::AssignedInLoop),
                    (false, false) => None,
                }
            }
            _ => Some(Variance::NotAParameterOrLocal),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::ScalarSignedness;
    use axle_hir_core::verdict::DivGuard;

    use axle_hir::expr::{HirArithBinary, HirAssignExpr, HirCastExpr};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirForOfStmt, HirLoopMeta, HirVariableDecl, HirWhileStmt};
    use axle_hir::visitor;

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
        struct DivGuardProbe {
            want: HirNodeId,
            found: Option<DivGuard>,
        }
        impl HirVisit for DivGuardProbe {
            fn visit_expr(&mut self, e: &HirExpr) {
                if e.id == self.want {
                    if let HirExprKind::ArithBinary(a) = &e.kind {
                        self.found = Some(*a.div_facts().guard);
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut probe = DivGuardProbe {
            want: id,
            found: None,
        };
        for f in &p.functions {
            probe.visit_block(&f.body);
        }
        probe
            .found
            .expect("the fixture division is reachable from the body")
    }

    /// A loop-invariant divisor inside a loop stamps the node's plan; the node
    /// is what codegen's `ops::div_guard::plan` reads.
    #[test]
    fn test_loop_invariant_divisor_stamps_the_node() {
        let divisor = node(2, HirType::I64, HirExprKind::Param(ParamId::new(0)));
        let mut p = program_with(vec![while_true(div(10, divisor))]);
        run(&mut p);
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
                    a.div_mut().set_guard(Stamped::new(
                        DivGuard::ProvenPositiveDivisor,
                        PassId::DivGuard,
                        Reason::ProvenPositiveDivisorRange,
                    ));
                }
            }
            visitor::walk_hir_expr_mut(self, e);
        }
    }

    /// A `Local` divisor read on node `2`.
    fn local_divisor(local: u32) -> HirExpr {
        node(2, HirType::I64, HirExprKind::Local(LocalId::new(local)))
    }

    /// A `Param` divisor read on node `2`.
    fn param_divisor() -> HirExpr {
        node(2, HirType::I64, HirExprKind::Param(ParamId::new(0)))
    }

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        stmt(HirStmtKind::Expression(e))
    }

    /// `while (true) { body }`, the loop the statements under test sit in.
    fn while_body(body: Vec<HirStmt>) -> HirStmt {
        stmt(HirStmtKind::While(HirWhileStmt {
            condition: node(999, HirType::Bool, HirExprKind::BoolLiteral(true)),
            body: HirBlock::new(body, Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        }))
    }

    /// `local = 7`, a write that makes `local` change between iterations.
    fn assign_local(local: u32) -> HirExpr {
        node(
            3,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(local)),
                value: Box::new(node(4, HirType::I64, HirExprKind::IntLiteral(7))),
            }),
        )
    }

    /// `let local : i64 = 7;` written inside a loop body: a fresh value each iteration.
    fn declare_local(local: u32) -> HirStmt {
        stmt(HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(local),
            name: format!("v{local}"),
            ty: HirType::I64,
            init: Some(node(4, HirType::I64, HirExprKind::IntLiteral(7))),
            mutability: Mutability::Mutable,
        }))
    }

    /// `for <local> of <iterable> { body }`, a `for-of` whose pattern binds `local`.
    fn for_of_binding(local: u32, body: Vec<HirStmt>) -> HirStmt {
        stmt(HirStmtKind::ForOf(HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(local)),
            iterable: node(90, HirType::I64, HirExprKind::IntLiteral(0)),
            body: HirBlock::new(body, Span::dummy()),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: HirLoopMeta::default(),
        }))
    }

    fn addr_of(inner: HirExpr) -> HirExpr {
        node(7, HirType::Ptr(None), HirExprKind::AddrOf(Box::new(inner)))
    }

    /// `(<quotient>) as i32`, the narrowing the array-index idiom wraps a division in.
    fn truncated(quotient: HirExpr) -> HirExpr {
        node(
            20,
            HirType::I32,
            HirExprKind::Cast(HirCastExpr {
                signedness: Default::default(),
                expr: Box::new(quotient),
                to: HirType::I32,
                kind: CastKind::IntTruncation,
                narrowing_fit: Default::default(),
            }),
        )
    }

    /// A division typed `i32`, with the divisor it is given.
    fn narrow_div(id: u32, divisor: HirExpr) -> HirExpr {
        node(
            id,
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Div,
                lhs: Box::new(node(id + 100, HirType::I32, HirExprKind::IntLiteral(100))),
                rhs: Box::new(divisor),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    /// The positive twin of the tests below: a local no loop writes is invariant.
    #[test]
    fn test_loop_invariant_divisor_local_never_written_in_the_loop_is_stamped() {
        let mut p = program_with(vec![while_body(vec![expr_stmt(div(10, local_divisor(5)))])]);
        run(&mut p);
        assert_eq!(
            guard_of(&p, HirNodeId::new(10)),
            DivGuard::MagicMultiplyInvariant
        );
    }

    /// A local the loop assigns changes between iterations, so a magic sequence
    /// computed once would divide by a stale value.
    #[test]
    fn test_loop_invariant_divisor_local_the_loop_assigns_is_not_stamped() {
        let body = vec![
            expr_stmt(assign_local(5)),
            expr_stmt(div(10, local_divisor(5))),
        ];
        let mut p = program_with(vec![while_body(body)]);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// `while ((d = 7) != 0) { 100 / d }`: the test runs every iteration, so a
    /// write in it makes the divisor loop-variant just as a write in the body
    /// does.
    #[test]
    fn test_loop_invariant_divisor_local_assigned_in_the_loop_test_is_not_stamped() {
        let looped = stmt(HirStmtKind::While(HirWhileStmt {
            condition: assign_local(5),
            body: HirBlock::new(vec![expr_stmt(div(10, local_divisor(5)))], Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        }));
        let mut p = program_with(vec![looped]);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// An address-taken local can be written through the alias anywhere, the
    /// loop included, so it is never invariant.
    #[test]
    fn test_loop_invariant_divisor_address_taken_local_is_not_stamped() {
        let body = vec![
            expr_stmt(addr_of(node(
                8,
                HirType::I64,
                HirExprKind::Local(LocalId::new(5)),
            ))),
            while_body(vec![expr_stmt(div(10, local_divisor(5)))]),
        ];
        let mut p = program_with(body);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// A `let` inside the loop binds a new value every iteration, so the local
    /// is loop-variant even though the loop never names it as an assignment.
    #[test]
    fn test_loop_invariant_divisor_local_declared_inside_the_loop_is_not_stamped() {
        let body = vec![declare_local(5), expr_stmt(div(10, local_divisor(5)))];
        let mut p = program_with(vec![while_body(body)]);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// The `for-of` pattern is rebound every iteration, so a divisor read from
    /// it is loop-variant.
    #[test]
    fn test_loop_invariant_divisor_for_of_binding_is_not_stamped() {
        let loop_stmt = for_of_binding(5, vec![expr_stmt(div(10, local_divisor(5)))]);
        let mut p = program_with(vec![loop_stmt]);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// A quotient truncated to a narrower integer is the array-index idiom, whose
    /// non-negativity guard the magic sequence would break. The divisor here is
    /// invariant, so only the truncation can refuse the node.
    #[test]
    fn test_loop_invariant_divisor_truncated_quotient_is_not_stamped() {
        let body = vec![expr_stmt(truncated(div(10, param_divisor())))];
        let mut p = program_with(vec![while_body(body)]);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// Only a 64-bit division is given the magic sequence; a narrower one keeps
    /// the hardware instruction.
    #[test]
    fn test_loop_invariant_divisor_narrow_division_is_not_stamped() {
        let divisor = node(2, HirType::I32, HirExprKind::Param(ParamId::new(0)));
        let mut p = program_with(vec![while_body(vec![expr_stmt(narrow_div(10, divisor))])]);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// A parameter whose address is taken can be rewritten through the alias.
    #[test]
    fn test_loop_invariant_divisor_address_taken_param_is_not_stamped() {
        let body = vec![
            expr_stmt(addr_of(node(
                8,
                HirType::I64,
                HirExprKind::Param(ParamId::new(0)),
            ))),
            while_body(vec![expr_stmt(div(10, param_divisor()))]),
        ];
        let mut p = program_with(body);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }
}

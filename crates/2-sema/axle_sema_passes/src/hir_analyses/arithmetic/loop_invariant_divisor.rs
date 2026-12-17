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
//!   * **divisor loop-invariant** — a parameter or a local that is neither
//!     written (a store to a parameter counts) nor address-taken anywhere in
//!     the function, so LICM can actually lift the prep out.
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

use axle_hir::expr::{HirArithBinary, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirBoundsPrecheck, HirForPattern, HirStmt, HirStmtKind};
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
            loop_modified: Vec::new(),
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

/// What a loop changes per iteration — the bindings a divisor read must avoid
/// to be invariant.
///
/// The write set is the one every invariance consumer reads
/// ([`HirBlock::binding_writes`], parameters included), nested loops with it. A
/// `let` is added on top: a fresh declaration is a new value each iteration
/// though no assignment names it. The caller adds the loop-level writes the body
/// cannot see: a loop's test, a C-`for`'s `update` clause and a `for-of`'s
/// pattern binding.
#[derive(Default)]
struct LoopModified {
    locals: HashSet<LocalId>,
    params: HashSet<ParamId>,
}

impl LoopModified {
    /// The bindings `body` writes or declares.
    fn of_body(body: &HirBlock) -> Self {
        let writes = body.binding_writes();
        let mut modified = LoopModified {
            locals: writes.locals,
            params: writes.params,
        };
        let mut declared = DeclaredLocals {
            locals: &mut modified.locals,
        };
        walk_hir_block(&mut declared, body);
        modified
    }

    /// Adds the bindings `expr` writes: a loop test or an `update` clause.
    fn absorb_expr(&mut self, expr: &HirExpr) {
        let writes = expr.binding_writes();
        self.locals.extend(writes.locals);
        self.params.extend(writes.params);
    }

    /// Adds the locals a `for-of` pattern rebinds every iteration.
    fn absorb_pattern(&mut self, pattern: &HirForPattern) {
        match pattern {
            HirForPattern::Identifier(id) => {
                self.locals.insert(*id);
            }
            HirForPattern::Destructure(ids) => self.locals.extend(ids.iter().copied()),
        }
    }
}

/// Collects every local a `let` declares anywhere in the walked subtree.
struct DeclaredLocals<'a> {
    locals: &'a mut HashSet<LocalId>,
}

impl HirVisit for DeclaredLocals<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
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
    /// What each enclosing loop changes per iteration (innermost last). Empty ⇒
    /// not inside a loop, so nothing is stamped.
    loop_modified: Vec<LoopModified>,
    /// Division nodes whose result is truncated to a narrower integer (the
    /// array-index idiom) — never stamped, so the range/nonneg guard-elision
    /// path owns them. Populated when a truncating `Cast` is visited, before
    /// the walk descends into the division it wraps.
    suppressed: HashSet<HirNodeId>,
}

impl HirVisit for Ctx<'_> {
    /// On entering a loop, snapshot everything it changes per iteration. Missing
    /// one leaves a loop-*variant* divisor looking invariant and stamped.
    ///
    /// A C-`for`'s `init` and `bounds_prechecks`, and a `for-of`'s iterable and
    /// `bounds_prechecks`, run once ahead of the first iteration, so they are
    /// walked outside the loop's frame: a division there has nothing to hoist
    /// above.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::While(w) => {
                let mut modified = LoopModified::of_body(&w.body);
                modified.absorb_expr(&w.condition);
                self.walk_in_loop(modified, stmt);
            }
            HirStmtKind::DoWhile(dw) => {
                let mut modified = LoopModified::of_body(&dw.body);
                modified.absorb_expr(&dw.condition);
                self.walk_in_loop(modified, stmt);
            }
            HirStmtKind::ForLoop(fl) => {
                let clauses: Vec<_> = [&fl.condition, &fl.update].into_iter().flatten().collect();
                let mut modified = LoopModified::of_body(&fl.body);
                for clause in &clauses {
                    modified.absorb_expr(clause);
                }
                if let Some(init) = &fl.init {
                    self.visit_stmt(init);
                }
                self.visit_prechecks(&fl.bounds_prechecks);
                self.loop_modified.push(modified);
                for clause in &clauses {
                    self.visit_expr(clause);
                }
                self.visit_block(&fl.body);
                self.loop_modified.pop();
            }
            HirStmtKind::ForOf(fo) => {
                let mut modified = LoopModified::of_body(&fo.body);
                modified.absorb_pattern(&fo.pattern);
                self.visit_expr(&fo.iterable);
                self.visit_prechecks(&fo.bounds_prechecks);
                self.loop_modified.push(modified);
                self.visit_block(&fo.body);
                self.loop_modified.pop();
            }
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::ArithBinary(a) = &expr.kind {
            if self.weighs_the_magic_multiply(expr, a) {
                self.judge_division(expr.id, a);
            }
        }

        self.suppress_if_index_idiom(expr);
        walk_hir_expr(self, expr);
    }
}

impl Ctx<'_> {
    /// A division immediately truncated to a narrower integer is the array-index
    /// idiom (`arr.get((v % len) as i32)`): `range` lowers it to `udiv`/`urem`
    /// with an `assume(idx >= 0)` that folds the guard, which the magic would break.
    /// The walk visits this `Cast` before descending into the division, so
    /// recording it now suppresses the later stamp.
    fn suppress_if_index_idiom(&mut self, expr: &HirExpr) {
        let HirExprKind::Cast(cast) = &expr.kind else {
            return;
        };
        if cast.kind != CastKind::IntTruncation {
            return;
        }
        let HirExprKind::ArithBinary(inner) = &cast.expr.kind else {
            return;
        };
        if matches!(inner.op, ArithOp::Div | ArithOp::Mod) {
            self.suppressed.insert(cast.expr.id);
        }
    }

    /// Walk `stmt` with `modified` as the innermost enclosing loop.
    fn walk_in_loop(&mut self, modified: LoopModified, stmt: &HirStmt) {
        self.loop_modified.push(modified);
        walk_hir_stmt(self, stmt);
        self.loop_modified.pop();
    }

    /// Walk the expressions of a loop's bounds prechecks, which run once in
    /// the preheader ahead of the first iteration.
    fn visit_prechecks(&mut self, prechecks: &[HirBoundsPrecheck]) {
        for expr in prechecks.iter().flat_map(HirBoundsPrecheck::exprs) {
            self.visit_expr(expr);
        }
    }

    /// A signed `i64` division or remainder inside a loop: the only shape the
    /// magic multiplier is ever weighed for.
    fn weighs_the_magic_multiply(&self, expr: &HirExpr, arith: &HirArithBinary) -> bool {
        matches!(arith.op, ArithOp::Div | ArithOp::Mod)
            && matches!(expr.ty, HirType::I64)
            && !self.loop_modified.is_empty()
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
    /// parameter or a local that is neither address-taken nor written in any
    /// enclosing loop.
    fn variance_of(&self, divisor: &HirExpr) -> Option<Variance> {
        match &divisor.kind {
            HirExprKind::Param(pid) => {
                let address_taken = self.addr_params.contains(pid);
                let assigned = self.loop_modified.iter().any(|m| m.params.contains(pid));
                match (address_taken, assigned) {
                    (true, _) => Some(Variance::AddressTaken),
                    (false, true) => Some(Variance::AssignedInLoop),
                    (false, false) => None,
                }
            }
            HirExprKind::Local(lid) => {
                let address_taken = self.addr_locals.contains(lid);
                let assigned = self.loop_modified.iter().any(|m| m.locals.contains(lid));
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

    use axle_hir::expr::{HirArithBinary, HirAssignExpr, HirCastExpr, HirLValue};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{
        HirForLoopStmt, HirForOfStmt, HirLoopMeta, HirVariableDecl, HirWhileStmt,
    };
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

    /// A store to a parameter inside the loop changes it between iterations, so
    /// a magic sequence computed once would divide by a stale value.
    #[test]
    fn test_loop_invariant_divisor_param_the_loop_assigns_is_not_stamped() {
        let write = node(
            3,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(ParamId::new(0)),
                value: Box::new(node(4, HirType::I64, HirExprKind::IntLiteral(7))),
            }),
        );
        let body = vec![expr_stmt(write), expr_stmt(div(10, param_divisor()))];
        let mut p = program_with(vec![while_body(body)]);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// The iterable of a `for-of` runs once before the first iteration, so a
    /// division in it has no loop to hoist its magic above.
    #[test]
    fn test_loop_invariant_divisor_for_of_iterable_runs_once_and_is_not_stamped() {
        let loop_stmt = stmt(HirStmtKind::ForOf(HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(5)),
            iterable: div(10, param_divisor()),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: HirLoopMeta::default(),
        }));
        let mut p = program_with(vec![loop_stmt]);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// A C-`for`'s `init` runs once, so a division in it is not weighed.
    #[test]
    fn test_loop_invariant_divisor_for_init_runs_once_and_is_not_stamped() {
        let loop_stmt = stmt(HirStmtKind::ForLoop(HirForLoopStmt {
            init: Some(Box::new(expr_stmt(div(10, param_divisor())))),
            condition: None,
            update: None,
            body: HirBlock::new(Vec::new(), Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        }));
        let mut p = program_with(vec![loop_stmt]);
        run(&mut p);
        assert_eq!(guard_of(&p, HirNodeId::new(10)), DivGuard::Checked);
    }

    /// The loop's own test runs every iteration, so a division there is still
    /// weighed: the walk outside the frame is the `init` alone.
    #[test]
    fn test_loop_invariant_divisor_for_condition_division_is_stamped() {
        let loop_stmt = stmt(HirStmtKind::ForLoop(HirForLoopStmt {
            init: None,
            condition: Some(div(10, param_divisor())),
            update: None,
            body: HirBlock::new(Vec::new(), Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        }));
        let mut p = program_with(vec![loop_stmt]);
        run(&mut p);
        assert_eq!(
            guard_of(&p, HirNodeId::new(10)),
            DivGuard::MagicMultiplyInvariant
        );
    }

    /// The node id of the division a precheck fixture carries.
    const PRECHECK_DIVISION: u32 = 25;

    /// `100 / <divisor>` as a hoisted precheck's base, the shape the loop
    /// preheader evaluates once.
    fn precheck_with(divisor: HirExpr) -> HirBoundsPrecheck {
        HirBoundsPrecheck {
            receiver: node(30, HirType::I64, HirExprKind::IntLiteral(0)),
            len_source: Default::default(),
            levels: Vec::new(),
            base: div(PRECHECK_DIVISION, divisor),
            window: Default::default(),
            extent: 1,
            index_limit: None,
            width: Default::default(),
        }
    }

    /// A `for`'s bounds precheck runs once in the preheader, which sits inside
    /// any outer loop: a division in it is weighed against that outer loop and
    /// not skipped.
    #[test]
    fn test_loop_invariant_divisor_for_precheck_inside_an_outer_loop_is_stamped() {
        let inner = stmt(HirStmtKind::ForLoop(HirForLoopStmt {
            init: None,
            condition: None,
            update: None,
            body: HirBlock::new(Vec::new(), Span::dummy()),
            bounds_prechecks: vec![precheck_with(param_divisor())],
            meta: HirLoopMeta::default(),
        }));
        let mut p = program_with(vec![while_body(vec![inner])]);
        run(&mut p);
        assert_eq!(
            guard_of(&p, HirNodeId::new(PRECHECK_DIVISION)),
            DivGuard::MagicMultiplyInvariant
        );
    }

    /// The same for a `for-of`'s bounds prechecks.
    #[test]
    fn test_loop_invariant_divisor_for_of_precheck_inside_an_outer_loop_is_stamped() {
        let inner = stmt(HirStmtKind::ForOf(HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(5)),
            iterable: node(90, HirType::I64, HirExprKind::IntLiteral(0)),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            bounds_prechecks: vec![precheck_with(param_divisor())],
            has_outer_continue: false,
            meta: HirLoopMeta::default(),
        }));
        let mut p = program_with(vec![while_body(vec![inner])]);
        run(&mut p);
        assert_eq!(
            guard_of(&p, HirNodeId::new(PRECHECK_DIVISION)),
            DivGuard::MagicMultiplyInvariant
        );
    }
}

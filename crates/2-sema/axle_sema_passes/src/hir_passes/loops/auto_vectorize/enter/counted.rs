//! A counted `while` read as the range its counter walks.
//!
//! ```text
//!   var i : i32 = lo;                          for (iv of lo..hi)        [lo..=hi for <=]
//!   while (i < hi) {                  ──►          body, iv read for i
//!       body                                   exit door: if (hi > lo) { i = hi; }
//!       i = i + 1;
//!   }
//! ```
//!
//! The one step is the range's own, so it leaves the body, and the counter is
//! renamed to an induction of its own: the counter stays an ordinary local that
//! the exit door sets once the loops have run, never a binding a `for … of`
//! would shadow.
//!
//! The reading holds only when the `while` runs exactly as the range does, so
//! each premise is a refusal:
//!
//! | Premise | Why |
//! |---|---|
//! | the counter is declared by the statement just before the loop, with an initialiser | nothing runs between the seed and the first test |
//! | the test is `counter < hi` or `counter <= hi`, over a bound of the counter's type | the range's end |
//! | the last statement is the one step by `1` | a step by another amount is another range |
//! | nothing else writes or borrows the counter | the range counts alone |
//! | no `break` or `continue` | an exit skips the step or the rest of the range |
//! | the body writes no name a bound reads | a `while` tests its bound again each time, a range once |
//!
//! Entry: the statements of one block and the position of a `while`. Exit: a
//! [`CountedWhile`], or the refusal of one premise.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, CmpOp, CompoundOp, IncDecOp};
use axle_hir_core::ty::HirType;
use axle_interval::RangeInclusion;

use axle_common::Mutability;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::query::BindingWrites;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl, HirWhileStmt};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt, HirVisit, HirVisitMut};

use crate::hir_passes::loops::auto_vectorize::refusal::{
    Refusal, BOUND_WRITTEN_IN_BODY, COUNTER_WRITTEN_IN_BODY, EXITS_BEFORE_THE_STEP,
    VECTORIZATION_DISABLED_BY_HINT,
};

/// A `while` read as a range: where the counter starts, where it stops and
/// what the body does once per value.
pub(super) struct CountedWhile {
    /// The local the `while` steps, declared just before it.
    pub(super) counter: LocalId,
    pub(super) counter_ty: HirType,
    /// The counter's first value.
    pub(super) lo: HirExpr,
    /// The bound the counter is tested against.
    pub(super) hi: HirExpr,
    /// Whether the test is `<=`, so the bound is itself a value of the range.
    pub(super) inclusion: RangeInclusion,
    /// The body without its step, which reads the counter as `counter`.
    pub(super) body: HirBlock,
    pub(super) span: Span,
}

impl CountedWhile {
    /// The `while` at `stmts[at]` read as a range, or the premise it fails.
    pub(super) fn of(stmts: &[HirStmt], at: usize) -> Result<Self, Refusal> {
        let shape = CountedShape::of(stmts, at).ok_or_else(Refusal::not_a_counted_while)?;
        shape.refuse_unsteady_body()?;
        Ok(shape.as_range())
    }

    /// This reading with the counter's reads in the body renamed to
    /// `induction`, the induction the rewrite walks the range with.
    pub(super) fn with_induction(mut self, induction: LocalId) -> Self {
        Rename {
            from: self.counter,
            to: induction,
        }
        .visit_block(&mut self.body);
        self
    }

    /// Whether `stmt` is the one step of `counter` by one: `counter = counter +
    /// 1`, `counter += 1`, `counter++` or `++counter`.
    #[allow(
        clippy::wildcard_enum_match_arm,
        reason = "a shape test: only the three step spellings qualify, and every other \
                  expression kind, present or added, is by definition not a step"
    )]
    fn is_unit_step(stmt: &HirStmt, counter: LocalId) -> bool {
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            return false;
        };

        let (target, adds_one) = match &expr.kind {
            HirExprKind::Assign(assign) => (
                &assign.target,
                Self::is_counter_plus_one(&assign.value, counter),
            ),
            HirExprKind::Compound(compound) => (
                &compound.target,
                matches!(compound.op, CompoundOp::Arith(ArithOp::Add))
                    && compound.value.as_int_literal() == Some(1),
            ),
            HirExprKind::IncDec(step) => (
                &step.target,
                matches!(step.op, IncDecOp::PreInc | IncDecOp::PostInc),
            ),
            _ => return false,
        };
        adds_one && target.as_local() == Some(counter)
    }

    /// Whether `value` is `counter + 1`, in either operand order.
    fn is_counter_plus_one(value: &HirExpr, counter: LocalId) -> bool {
        let HirExprKind::ArithBinary(sum) = &value.kind else {
            return false;
        };

        if !matches!(sum.op, ArithOp::Add) {
            return false;
        }

        let is_one = |operand: &HirExpr| operand.as_int_literal() == Some(1);
        let is_counter = |operand: &HirExpr| operand.reads_local() == Some(counter);

        (is_counter(&sum.lhs) && is_one(&sum.rhs)) || (is_one(&sum.lhs) && is_counter(&sum.rhs))
    }
}

/// A `while` with the form of a counted loop, before its body is asked
/// whether it lets the count stand.
struct CountedShape<'h> {
    /// The counter's declaration, the statement just before the loop.
    seed: &'h HirVariableDecl,
    looped: &'h HirWhileStmt,
    lo: &'h HirExpr,
    hi: &'h HirExpr,
    inclusion: RangeInclusion,
    /// The body without its closing step.
    rest: &'h [HirStmt],
    span: Span,
}

impl<'h> CountedShape<'h> {
    /// The form alone: a counter declared just above, tested against a bound
    /// of its type, and stepped by one as the body's last statement.
    fn of(stmts: &'h [HirStmt], at: usize) -> Option<Self> {
        let stmt = stmts.get(at)?;
        let HirStmtKind::While(looped) = &stmt.kind else {
            return None;
        };

        let seed = stmts.get(at.checked_sub(1)?)?.as_variable_decl()?;
        let lo = Self::first_value(seed)?;
        let bound = UpperBound::tested_by(&looped.condition, seed)?;
        let rest = Self::body_before_the_step(&looped.body, seed.local)?;
        Some(Self {
            seed,
            looped,
            lo,
            hi: bound.hi,
            inclusion: bound.inclusion,
            rest,
            span: stmt.span,
        })
    }

    /// The counter's first value, when `seed` declares a mutable `i32` or
    /// `i64` with one.
    fn first_value(seed: &'h HirVariableDecl) -> Option<&'h HirExpr> {
        let counted_type = matches!(seed.ty, HirType::I32 | HirType::I64);
        let steppable = matches!(seed.mutability, Mutability::Mutable);
        seed.init.as_ref().filter(|_| counted_type && steppable)
    }

    /// The statements of `body` ahead of its last one, when that last one is
    /// the step of `counter` by one and the block yields no value after it.
    fn body_before_the_step(body: &'h HirBlock, counter: LocalId) -> Option<&'h [HirStmt]> {
        let (step, rest) = body.stmts.split_last()?;
        let steps_last = body.result.is_none() && CountedWhile::is_unit_step(step, counter);
        steps_last.then_some(rest)
    }

    /// The range this shape counts, its body copied without the step.
    fn as_range(&self) -> CountedWhile {
        CountedWhile {
            counter: self.seed.local,
            counter_ty: self.seed.ty.clone(),
            lo: self.lo.clone(),
            hi: self.hi.clone(),
            inclusion: self.inclusion,
            body: HirBlock::new(self.rest.to_vec(), self.looped.body.span),
            span: self.span,
        }
    }

    /// The premises the body must keep for the count to be the trip count:
    /// the step runs on every iteration, and neither the counter nor a bound
    /// moves otherwise.
    fn refuse_unsteady_body(&self) -> Result<(), Refusal> {
        if self.looped.meta.forbids_vectorization() {
            return Err(Refusal::shape(VECTORIZATION_DISABLED_BY_HINT));
        }

        let mut writes = BindingWrites::default();
        let mut exits = LoopExits::default();
        for stmt in self.rest {
            let written = stmt.binding_writes();
            writes.locals.extend(written.locals);
            writes.params.extend(written.params);
            exits.visit_stmt(stmt);
        }

        if writes.locals.contains(&self.seed.local) {
            return Err(Refusal::shape(COUNTER_WRITTEN_IN_BODY));
        }

        if exits.found {
            return Err(Refusal::shape(EXITS_BEFORE_THE_STEP));
        }

        if writes.rewrites(self.lo) || writes.rewrites(self.hi) {
            return Err(Refusal::shape(BOUND_WRITTEN_IN_BODY));
        }

        Ok(())
    }
}

/// The bound a `while` tests its counter against.
struct UpperBound<'h> {
    hi: &'h HirExpr,
    /// Whether the test is `<=`.
    inclusion: RangeInclusion,
}

impl<'h> UpperBound<'h> {
    /// The bound of `condition` when it is `counter < hi` or `counter <= hi`,
    /// `hi` of the counter's type and not the counter itself.
    fn tested_by(condition: &'h HirExpr, seed: &HirVariableDecl) -> Option<Self> {
        let HirExprKind::CmpBinary(test) = &condition.kind else {
            return None;
        };

        let inclusion = match test.op {
            CmpOp::Less => RangeInclusion::Exclusive,
            CmpOp::LessEq => RangeInclusion::Inclusive,
            CmpOp::Eq | CmpOp::NotEq | CmpOp::Greater | CmpOp::GreaterEq => return None,
        };

        let counter = Some(seed.local);
        let hi = &*test.rhs;
        let tests_the_counter =
            test.lhs.reads_local() == counter && hi.ty == seed.ty && hi.reads_local() != counter;
        tests_the_counter.then_some(Self { hi, inclusion })
    }
}

/// Whether a statement of the body breaks out of the loop or skips to the next
/// trip, at any depth.
#[derive(Default)]
struct LoopExits {
    found: bool,
}

impl HirVisit for LoopExits {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Break | HirStmtKind::Continue) {
            self.found = true;
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Every read of one local rewritten as a read of another.
struct Rename {
    from: LocalId,
    to: LocalId,
}

impl HirVisitMut for Rename {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Local(local) = &mut expr.kind {
            if *local == self.from {
                *local = self.to;
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

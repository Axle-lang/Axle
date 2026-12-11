//! The reference index of a group on the first iteration of every level, as an
//! expression the preheader can evaluate.
//!
//! Built by substitution, never by re-association: the access's own index
//! expression, with each counter replaced by its first value, each cursor by
//! its value at the access's phase on the first iteration, and each derived
//! local by its initialiser read where it was declared. Every other node is
//! kept with its type, so the preheader computes the very machine value the
//! access forms on its first iteration — wrapping where the access wraps — and
//! the kernel's argument starts from the value the program has, not from the
//! integer the canonical form denotes
//! (`axle_sema_kernel::induction::span`).
//!
//! Only the shapes the canonicaliser accepts reach here; anything else answers
//! `None` and the group is not prechecked.

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ops::{ArithOp, CastKind, IncDecOp};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArithOverflow, OverflowSafety};

use axle_hir::expr::{HirArithBinary, HirCastExpr, HirExpr, HirExprKind, HirLValue};

use axle_sema_facts::loops::cursor::CursorStep;
use axle_sema_kernel::induction::LevelId;

use super::nest::{Nest, Positions};

/// `idx` on the first iteration of every level of `path`, read at `positions`.
pub(super) fn at_first_iteration(
    nest: &Nest<'_>,
    path: &[LevelId],
    positions: &Positions,
    idx: &HirExpr,
) -> Option<HirExpr> {
    Substitute {
        nest,
        path,
        positions,
    }
    .expr(idx)
}

struct Substitute<'a, 'h> {
    nest: &'a Nest<'h>,
    path: &'a [LevelId],
    positions: &'a Positions,
}

impl Substitute<'_, '_> {
    fn expr(&self, e: &HirExpr) -> Option<HirExpr> {
        let kind = match &e.kind {
            HirExprKind::IntLiteral(_)
            | HirExprKind::Param(_)
            | HirExprKind::Field(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::SelfExpr => return Some(e.clone()),
            HirExprKind::Local(id) => return self.local(*id, e),
            HirExprKind::IncDec(d) => return self.embedded_step(d.op, &d.target, e),
            HirExprKind::ArithBinary(ab) => {
                let mut ab = ab.clone();
                ab.lhs = Box::new(self.expr(&ab.lhs)?);
                ab.rhs = Box::new(self.expr(&ab.rhs)?);
                HirExprKind::ArithBinary(ab)
            }
            HirExprKind::BitBinary(bb) => {
                let mut bb = bb.clone();
                bb.lhs = Box::new(self.expr(&bb.lhs)?);
                HirExprKind::BitBinary(bb)
            }
            HirExprKind::Unary(u) => {
                let mut u = u.clone();
                u.operand = Box::new(self.expr(&u.operand)?);
                HirExprKind::Unary(u)
            }
            HirExprKind::Cast(c) => {
                let mut c = c.clone();
                c.expr = Box::new(self.expr(&c.expr)?);
                HirExprKind::Cast(c)
            }
            _ => return None,
        };
        Some(HirExpr::new(e.id, e.span, e.ty.clone(), kind))
    }

    fn local(&self, id: LocalId, e: &HirExpr) -> Option<HirExpr> {
        for (depth, &l) in self.path.iter().enumerate() {
            let level = self.nest.level(l);
            let position = self.positions.at(l);
            if level.shape.induction == id {
                return Some(retyped(level.shape.first.clone(), &e.ty));
            }
            if let Some(cursor) = level.locals.cursor(id) {
                if position == cursor.at {
                    return None;
                }
                let steps = i128::from(position > cursor.at);
                return Some(plus(e.clone(), steps * cursor.step));
            }
            if let Some(derived) = level.locals.derived(id) {
                if derived.at >= position {
                    return None;
                }
                let mut positions = self.positions.clone();
                positions.set(l, derived.at);
                let init = Substitute {
                    nest: self.nest,
                    path: &self.path[..=depth],
                    positions: &positions,
                }
                .expr(derived.init)?;
                return Some(retyped(init, &e.ty));
            }
        }
        Some(e.clone())
    }

    /// `c++` / `++c` inside the cursor's own increment statement: the value
    /// read before or after the step.
    fn embedded_step(&self, op: IncDecOp, target: &HirLValue, e: &HirExpr) -> Option<HirExpr> {
        let HirLValue::Local(id) = target else {
            return None;
        };
        let cursor = self.path.iter().find_map(|&l| {
            self.nest
                .level(l)
                .locals
                .cursor(*id)
                .filter(|c| c.at == self.positions.at(l))
        })?;
        let read = HirExpr::new(e.id, e.span, e.ty.clone(), HirExprKind::Local(*id));
        match (cursor.spelled, op) {
            (CursorStep::PostInExpr, IncDecOp::PostInc | IncDecOp::PostDec) => Some(read),
            (CursorStep::PreInExpr, IncDecOp::PreInc | IncDecOp::PreDec) => {
                Some(plus(read, cursor.step))
            }
            _ => None,
        }
    }
}

/// `e + delta` in `e`'s own type, taken modulo the width: the precheck argues
/// about the formed index modulo `2^bits`, and it evaluates before the loop,
/// where an exact sum would trap on a value the loop may never reach.
fn plus(e: HirExpr, delta: i128) -> HirExpr {
    if delta == 0 {
        return e;
    }
    let ty = e.ty.clone();
    let span = e.span;
    let literal = HirExpr::new(
        HirNodeId::SYNTHETIC,
        span,
        ty.clone(),
        HirExprKind::IntLiteral(delta),
    );
    HirExpr::new(
        HirNodeId::SYNTHETIC,
        span,
        ty.clone(),
        HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(e),
            rhs: Box::new(literal),
            signedness: ty.scalar_signedness(),
            unified_ty: ty,
            div: Default::default(),
            exactness: OverflowSafety::of(ArithOverflow::Wrapping),
        }),
    )
}

/// `value` read as `ty`: widened by its own signedness when the two differ.
/// The induction's bounds are admitted only when they fit its type
/// (`nest::induction_exact`), so the widening keeps the value.
fn retyped(value: HirExpr, ty: &HirType) -> HirExpr {
    if &value.ty == ty {
        return value;
    }
    let span = value.span;
    let signedness = value.ty.scalar_signedness();
    HirExpr::new(
        HirNodeId::SYNTHETIC,
        span,
        ty.clone(),
        HirExprKind::Cast(HirCastExpr {
            expr: Box::new(value),
            to: ty.clone(),
            kind: CastKind::IntWidening,
            narrowing_fit: Default::default(),
            signedness,
        }),
    )
}

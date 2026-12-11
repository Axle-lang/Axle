//! The binding a size effect is tracked on, and what one expression does to
//! its size: whether it reads the binding, whether a store may reach the size
//! field, and the literal growth a store makes on it.

use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp};
use axle_hir_core::verdict::{CalleeWrites, FieldSlot};

use axle_hir::expr::{ExprWrite, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;

use super::SizeEffect;

/// The binding a size-effect is tracked on: parameter position + the size field
/// of its class. `param == 0` also matches a `SelfExpr` receiver.
pub(super) struct TrackedBinding<'p> {
    pub(super) param: usize,
    /// The size field, typed against the tracked parameter's class.
    pub(super) size: FieldSlot,
    /// The program that says which classes may name the same object.
    pub(super) program: &'p HirProgram,
}

impl TrackedBinding<'_> {
    /// Whether a store into `slot` may change the tracked size: it fills the
    /// size's index, typed against a class that may be the tracked object's
    /// (the same class, a base it inherits the field from, or a subclass).
    fn reaches(&self, slot: FieldSlot) -> bool {
        slot.index == self.size.index
            && self
                .program
                .may_be_one_object(slot.origin, self.size.origin)
    }

    /// The effect of a call not handed the binding, from what it may write: it
    /// leaves the size alone only if none of its stores can reach it.
    pub(super) fn unhanded(&self, writes: &CalleeWrites) -> SizeEffect {
        match writes.stored_slots() {
            Some(slots) if slots.iter().all(|slot| !self.reaches(*slot)) => SizeEffect::AtLeast(0),
            Some(_) | None => SizeEffect::Unknown,
        }
    }

    /// Whether `e` reads the tracked binding (`SelfExpr` when `param == 0`, or
    /// the matching `Param`).
    pub(super) fn reads(&self, e: &HirExpr) -> bool {
        match &e.kind {
            HirExprKind::SelfExpr => self.param == 0,
            HirExprKind::Param(p) => p.0 as usize == self.param,
            _ => false,
        }
    }

    /// What `e` does to the tracked size when it is a store that can reach it, and
    /// `None` for any other expression.
    ///
    /// A store into the size's field is told apart by its slot (the declaring class
    /// and the field index), not by the name it is spelled through: only the
    /// tracked binding itself proves the object, so a store through a local alias,
    /// another parameter or a field path may be the same object and reads `Unknown`.
    /// A store through a pointer, the address of the size field, and a rebind of
    /// the tracked binding read `Unknown` too.
    pub(super) fn store_effect(&self, e: &HirExpr) -> Option<SizeEffect> {
        match e.kind.write()? {
            ExprWrite::Place(HirLValue::Field {
                receiver,
                index,
                origin,
                ..
            }) if self.reaches(FieldSlot {
                origin: *origin,
                index: *index,
            }) =>
            {
                match self.reads(receiver) {
                    true => Some(
                        self.growth_of(e)
                            .map_or(SizeEffect::Unknown, SizeEffect::AtLeast),
                    ),
                    false => Some(SizeEffect::Unknown),
                }
            }
            ExprWrite::Place(HirLValue::Param(p)) if p.0 as usize == self.param => {
                Some(SizeEffect::Unknown)
            }
            ExprWrite::Place(HirLValue::Deref(_)) => Some(SizeEffect::Unknown),
            ExprWrite::Place(
                HirLValue::Field { .. }
                | HirLValue::Local(_)
                | HirLValue::Param(_)
                | HirLValue::Index { .. }
                | HirLValue::Error,
            ) => None,
            ExprWrite::AddrOf(inner) => {
                let reaches_the_size = self.reads(inner)
                    || matches!(&inner.kind, HirExprKind::Field(f) if self.reaches(f.slot()));
                reaches_the_size.then_some(SizeEffect::Unknown)
            }
        }
    }

    /// The literal growth a store into the tracked size makes on itself:
    /// `self.F = self.F + k`, `self.F += k` (`k >= 0`), or `self.F++`. `None` for
    /// any other store, which may shrink it.
    fn growth_of(&self, e: &HirExpr) -> Option<i128> {
        let non_negative_literal = |v: &HirExpr| match &v.kind {
            HirExprKind::IntLiteral(k) if *k >= 0 => Some(*k),
            _ => None,
        };
        match &e.kind {
            HirExprKind::Assign(a) => {
                let HirExprKind::ArithBinary(b) = &a.value.kind else {
                    return None;
                };
                let reads_the_size = matches!(&b.lhs.kind, HirExprKind::Field(f)
                    if f.index == self.size.index && self.reads(&f.receiver));
                match (b.op, reads_the_size) {
                    (ArithOp::Add, true) => non_negative_literal(&b.rhs),
                    _ => None,
                }
            }
            HirExprKind::Compound(c) => match c.op {
                CompoundOp::Arith(ArithOp::Add) => non_negative_literal(&c.value),
                CompoundOp::Arith(_) | CompoundOp::Bit(_) => None,
            },
            HirExprKind::IncDec(d) => match d.op {
                IncDecOp::PreInc | IncDecOp::PostInc => Some(1),
                IncDecOp::PreDec | IncDecOp::PostDec => None,
            },
            _ => None,
        }
    }
}

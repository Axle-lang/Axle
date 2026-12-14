//! Pure-leaf expressions — a name or a literal a rewrite may copy or drop
//! without re-ordering a side effect, and the bare-name reads built on them.
//!
//! Split from [`crate::expr::predicates`] because the question here is *which leaf is
//! this*, not *what shape does the tree have*.

use axle_hir_core::ids::{LocalId, ParamId};

use crate::expr::{HirExpr, HirExprKind};

impl HirExpr {
    /// `true` when `self` is a pure-leaf reference — a `Local`,
    /// `Param`, or `SelfExpr`. A rewrite may duplicate or drop one of
    /// these without re-ordering a side effect.
    pub fn is_pure_leaf(&self) -> bool {
        matches!(
            self.kind,
            HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::SelfExpr
        )
    }

    /// The local `self` reads, when it is nothing else — the expression twin of
    /// [`crate::expr::HirLValue::as_local`], named apart so a caller asking either one cannot
    /// be mistaken for the other.
    pub fn reads_local(&self) -> Option<LocalId> {
        if let HirExprKind::Local(id) = &self.kind {
            return Some(*id);
        }
        None
    }

    /// The parameter `self` reads, when it is nothing else.
    pub fn reads_param(&self) -> Option<ParamId> {
        if let HirExprKind::Param(id) = &self.kind {
            return Some(*id);
        }
        None
    }

    /// `true` when `self` and `other` denote the same pure-leaf value:
    /// the same `Local` / `Param` / `SelfExpr`, or an equal `IntLiteral` /
    /// `BoolLiteral` / `CharLiteral` / `StringLiteral` — every leaf
    /// whose payload is `Eq`.
    ///
    /// `FloatLiteral` is deliberately **excluded**: `f64` is not `Eq`
    /// (`NaN != NaN`), so treating two float literals as the same value
    /// is unsound. `NullLiteral` is excluded too — equality of two
    /// `null`s carries no value identity worth the conservative
    /// recognition here. Structurally-identical arith subtrees are
    /// intentionally **not** equal — detecting `(a+b) - (a+b) → 0`
    /// needs a structural-eq walker and is GVN territory.
    pub fn same_pure_leaf(&self, other: &HirExpr) -> bool {
        match (&self.kind, &other.kind) {
            (HirExprKind::Local(a), HirExprKind::Local(b)) => a == b,
            (HirExprKind::Param(a), HirExprKind::Param(b)) => a == b,
            (HirExprKind::SelfExpr, HirExprKind::SelfExpr) => true,
            (HirExprKind::IntLiteral(a), HirExprKind::IntLiteral(b)) => a == b,
            (HirExprKind::BoolLiteral(a), HirExprKind::BoolLiteral(b)) => a == b,
            (HirExprKind::CharLiteral(a), HirExprKind::CharLiteral(b)) => a == b,
            (HirExprKind::StringLiteral(a), HirExprKind::StringLiteral(b)) => a == b,
            _ => false,
        }
    }

    /// `true` when `self` and `other` compute the same value from the same
    /// reads, in the grammar whose re-evaluation changes nothing: the pure
    /// leaves of [`Self::same_pure_leaf`], a float literal of equal bits, an
    /// indexed read, a unary, arithmetic or bitwise operator and a cast over
    /// such operands.
    ///
    /// Anything outside it — a call, an assignment, an allocation — answers
    /// `false`, so a caller that drops one of two spellings never drops an
    /// effect. Types must agree: the same tree at another width is another
    /// computation. The overflow meaning of an arithmetic operator or a negation
    /// is part of the value (`a + b` and `wrappingAdd(a, b)` differ at the
    /// width's edge); the proof stamps of an index and of an operator are
    /// per-site policy and are not compared. The signedness witnesses follow
    /// from the operand types, which the recursion already requires equal.
    pub fn same_pure_value(&self, other: &HirExpr) -> bool {
        if self.ty != other.ty {
            return false;
        }

        match (&self.kind, &other.kind) {
            (HirExprKind::FloatLiteral(a), HirExprKind::FloatLiteral(b)) => {
                a.to_bits() == b.to_bits()
            }
            (HirExprKind::Global(a), HirExprKind::Global(b)) => a == b,
            (HirExprKind::Index(a), HirExprKind::Index(b)) => {
                a.receiver.same_pure_value(&b.receiver) && a.idx.same_pure_value(&b.idx)
            }
            (HirExprKind::ArithBinary(a), HirExprKind::ArithBinary(b)) => {
                a.op == b.op
                    && a.exactness.meaning == b.exactness.meaning
                    && a.lhs.same_pure_value(&b.lhs)
                    && a.rhs.same_pure_value(&b.rhs)
            }
            (HirExprKind::BitBinary(a), HirExprKind::BitBinary(b)) => {
                a.op == b.op && a.lhs.same_pure_value(&b.lhs) && a.rhs.same_pure_value(&b.rhs)
            }
            (HirExprKind::Unary(a), HirExprKind::Unary(b)) => {
                a.op == b.op
                    && a.exactness.meaning == b.exactness.meaning
                    && a.operand.same_pure_value(&b.operand)
            }
            (HirExprKind::Cast(a), HirExprKind::Cast(b)) => {
                a.kind == b.kind && a.to == b.to && a.expr.same_pure_value(&b.expr)
            }
            _ => self.same_pure_leaf(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ArithOverflow, OverflowSafety};

    use super::*;
    use crate::expr::HirArithBinary;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn sum(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        }))
    }

    #[test]
    fn test_same_pure_value_equal_arithmetic_trees_agree() {
        let a = sum(local(0), local(1));
        let b = sum(local(0), local(1));
        assert!(a.same_pure_value(&b));
    }

    #[test]
    fn test_same_pure_value_wrapping_and_plain_sum_disagree() {
        let plain = sum(local(0), local(1));
        let mut wrapping = sum(local(0), local(1));
        let HirExprKind::ArithBinary(payload) = &mut wrapping.kind else {
            panic!("sum builds an ArithBinary");
        };
        payload.exactness = OverflowSafety::of(ArithOverflow::Wrapping);
        assert!(!plain.same_pure_value(&wrapping));
    }

    #[test]
    fn test_same_pure_value_different_operand_disagrees() {
        let a = sum(local(0), local(1));
        let b = sum(local(0), local(2));
        assert!(!a.same_pure_value(&b));
    }

    #[test]
    fn test_same_pure_value_a_float_literal_compares_by_bits() {
        let float = |v: f64| {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::F64,
                HirExprKind::FloatLiteral(v),
            )
        };
        assert!(float(0.0).same_pure_value(&float(0.0)));
        assert!(!float(0.0).same_pure_value(&float(-0.0)));
        assert!(float(f64::NAN).same_pure_value(&float(f64::NAN)));
    }
}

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
}

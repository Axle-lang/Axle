//! What a literal says: its integer, its count, its `bool`, and whether writing
//! it twice costs anything. Every answer goes through [`HirExpr::as_literal`],
//! the one match over the literal kinds.

use crate::expr::{HirExpr, LiteralRef};

impl HirExpr {
    /// The `i128` payload when `self` is an `IntLiteral`, else `None`.
    /// Canonical accessor so passes that test or extract an integer
    /// literal (const-fold, strength-reduce, alloc routing, …) don't
    /// each re-match `HirExprKind::IntLiteral`.
    ///
    /// A shortcut for `self.as_literal().and_then(LiteralRef::as_int)`,
    /// keeping the single `IntLiteral` match in `super::project`.
    pub fn as_int_literal(&self) -> Option<i128> {
        self.as_literal().and_then(LiteralRef::as_int)
    }

    /// The number of elements `self` counts, when it is a literal that is not
    /// negative; `None` for a count only the run knows.
    pub fn constant_count(&self) -> Option<u64> {
        self.as_int_literal().and_then(|n| u64::try_from(n).ok())
    }

    /// The value of a `true` or a `false` written out, else `None`.
    pub fn as_bool_literal(&self) -> Option<bool> {
        match self.as_literal()? {
            LiteralRef::Bool(value) => Some(value),
            LiteralRef::Int(_)
            | LiteralRef::Float(_)
            | LiteralRef::Char(_)
            | LiteralRef::Str(_)
            | LiteralRef::Null => None,
        }
    }

    /// `true` when `self` is a number, a `bool`, a `char` or `null` written out:
    /// a value that costs nothing to repeat. A string literal is left out, since
    /// it names storage.
    pub fn is_plain_literal(&self) -> bool {
        self.as_literal().is_some_and(|literal| match literal {
            LiteralRef::Int(_)
            | LiteralRef::Float(_)
            | LiteralRef::Bool(_)
            | LiteralRef::Char(_)
            | LiteralRef::Null => true,
            LiteralRef::Str(_) => false,
        })
    }

    /// `true` when `self` is a literal whose value is all zero bits
    /// ([`LiteralRef::is_all_zero_bits`]).
    pub fn is_all_zero_bits(&self) -> bool {
        self.as_literal().is_some_and(LiteralRef::is_all_zero_bits)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, StringId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirExprKind;

    const LITERAL: i128 = 42;

    fn of(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local_read() -> HirExpr {
        of(HirExprKind::Local(LocalId::new(0)))
    }

    #[test]
    fn test_as_int_literal_int_returns_its_value() {
        assert_eq!(
            of(HirExprKind::IntLiteral(LITERAL)).as_int_literal(),
            Some(LITERAL)
        );
    }

    #[test]
    fn test_is_plain_literal_leaves_out_a_string_and_a_read() {
        let kinds = [
            HirExprKind::IntLiteral(LITERAL),
            HirExprKind::BoolLiteral(true),
            HirExprKind::NullLiteral,
        ];
        for kind in kinds {
            assert!(of(kind.clone()).is_plain_literal(), "{kind:?}");
        }
        assert!(!of(HirExprKind::StringLiteral(StringId::new(0))).is_plain_literal());
        assert!(!local_read().is_plain_literal());
    }

    #[test]
    fn test_constant_count_refuses_a_negative_and_a_dynamic_count() {
        const COUNT: u64 = 7;
        assert_eq!(
            of(HirExprKind::IntLiteral(i128::from(COUNT))).constant_count(),
            Some(COUNT)
        );
        assert_eq!(of(HirExprKind::IntLiteral(-1)).constant_count(), None);
        assert_eq!(local_read().constant_count(), None);
    }

    #[test]
    fn test_as_bool_literal_answers_a_written_bool_only() {
        assert_eq!(
            of(HirExprKind::BoolLiteral(true)).as_bool_literal(),
            Some(true)
        );
        assert_eq!(
            of(HirExprKind::BoolLiteral(false)).as_bool_literal(),
            Some(false)
        );
        assert_eq!(of(HirExprKind::IntLiteral(1)).as_bool_literal(), None);
        assert_eq!(local_read().as_bool_literal(), None);
    }
}

#[cfg(test)]
#[path = "literal_tests.rs"]
mod literal_tests;

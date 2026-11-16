//! The children a trivial-leaf expression is built from — the whitelist the
//! inliner and the parameter rewriters substitute through.
//!
//! Pipeline role: read by `hir_passes` rewrites (`rewrite_params_in_place`,
//! `renumber_in_place`, …) and by [`super::evaluation`]'s repeatability
//! predicates. Entry: any expression. Exit: its children when it is inside the
//! whitelist, `None` when it is not. Both matches name every variant, so a kind
//! joining the HIR is classified here before the workspace compiles.

use crate::expr::{HirExpr, HirExprKind};

impl HirExpr {
    /// Children of a trivial-leaf expression that downstream
    /// transformations (`rewrite_params_in_place`,
    /// `renumber_in_place`, …) must recurse into.
    ///
    /// Returns:
    /// - `None` — `self` is **outside** the trivial-leaf whitelist;
    ///   callers reject the whole expression.
    /// - `Some(vec![])` — pure leaf (literal / scalar `Global` / `Local` /
    ///   `Param` / `SelfExpr`); no children to recurse into.
    /// - `Some(...)` — recursive case (`Unary`, `ArithBinary`,
    ///   `CmpBinary`, `BitBinary`); children to descend into.
    ///
    /// Single source of truth so a new variant joining the whitelist
    /// only needs to update one match arm here. Mirror in
    /// [`Self::trivial_leaf_children_mut`] keeps the same shape.
    pub fn trivial_leaf_children(&self) -> Option<Vec<&HirExpr>> {
        match &self.kind {
            // Not a leaf shape the inliner substitutes: a prefetch is minted
            // against one loop's induction and means nothing moved elsewhere.
            HirExprKind::Prefetch(_) => None,

            // A string global stands where a `StringLiteral` would, and is
            // kept out of the whitelist with it.
            HirExprKind::Global(_) if self.ty.is_string() => None,

            // A scalar global use materialises its stamped constant: no load.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::Global(_)
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr => Some(Vec::new()),
            HirExprKind::Unary(u) => Some(vec![&u.operand]),
            HirExprKind::ArithBinary(ab) => Some(vec![&ab.lhs, &ab.rhs]),
            HirExprKind::CmpBinary(cb) => Some(vec![&cb.lhs, &cb.rhs]),
            HirExprKind::BitBinary(bb) => Some(vec![&bb.lhs, &bb.rhs]),

            // All other variants exit the trivial-leaf whitelist, listed
            // explicitly so the `wildcard_enum_match_arm = deny` lint breaks the
            // build when a new variant joins `HirExprKind`.
            HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Error => None,
        }
    }

    /// `&mut` mirror of [`Self::trivial_leaf_children`]. The returned
    /// `Vec` borrows from `self`, so callers consume children
    /// in-place without re-matching the variant.
    pub fn trivial_leaf_children_mut(&mut self) -> Option<Vec<&mut HirExpr>> {
        let is_string = self.ty.is_string();
        match &mut self.kind {
            // Not a leaf shape the inliner substitutes: a prefetch is minted
            // against one loop's induction and means nothing moved elsewhere.
            HirExprKind::Prefetch(_) => None,
            HirExprKind::Global(_) if is_string => None,

            // A scalar global use materialises its stamped constant: no load.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::Global(_)
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr => Some(Vec::new()),
            HirExprKind::Unary(u) => Some(vec![&mut u.operand]),
            HirExprKind::ArithBinary(ab) => Some(vec![&mut ab.lhs, &mut ab.rhs]),
            HirExprKind::CmpBinary(cb) => Some(vec![&mut cb.lhs, &mut cb.rhs]),
            HirExprKind::BitBinary(bb) => Some(vec![&mut bb.lhs, &mut bb.rhs]),

            // Mirror of `trivial_leaf_children`: list every
            // non-trivial variant so the deny-lint flags drift.
            HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Error => None,
        }
    }
}

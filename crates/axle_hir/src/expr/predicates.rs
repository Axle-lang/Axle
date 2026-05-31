//! `HirExpr` classification predicates and leaf accessors — pure,
//! read-only helpers shared across sema passes and codegen so the
//! match arms that decide "is this a literal / pure leaf / trivial
//! sub-tree" live in one place.

use super::{HirExpr, HirExprKind};

impl HirExpr {
    /// The `i64` payload when `self` is an `IntLiteral`, else `None`.
    /// Canonical accessor so passes that test or extract an integer
    /// literal (const-fold, strength-reduce, alloc routing, …) don't
    /// each re-match `HirExprKind::IntLiteral`.
    pub fn as_int_literal(&self) -> Option<i64> {
        if let HirExprKind::IntLiteral(v) = &self.kind {
            Some(*v)
        } else {
            None
        }
    }

    /// `true` when `self` is a pure-leaf reference — a `Local`,
    /// `Param`, or `This`. A rewrite may duplicate or drop one of
    /// these without re-ordering a side effect.
    pub fn is_pure_leaf(&self) -> bool {
        matches!(
            self.kind,
            HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::This
        )
    }

    /// `true` when `self` and `other` denote the same pure-leaf value:
    /// the same `Local` / `Param` / `This`, or the same `IntLiteral` /
    /// `BoolLiteral`. Structurally-identical arith subtrees are
    /// intentionally **not** equal — detecting `(a+b) - (a+b) → 0`
    /// needs a structural-eq walker and is GVN territory.
    pub fn same_pure_leaf(&self, other: &HirExpr) -> bool {
        match (&self.kind, &other.kind) {
            (HirExprKind::Local(a), HirExprKind::Local(b)) => a == b,
            (HirExprKind::Param(a), HirExprKind::Param(b)) => a == b,
            (HirExprKind::This, HirExprKind::This) => true,
            (HirExprKind::IntLiteral(a), HirExprKind::IntLiteral(b)) => a == b,
            (HirExprKind::BoolLiteral(a), HirExprKind::BoolLiteral(b)) => a == b,
            _ => false,
        }
    }

    /// `true` iff `self` is a side-effect-free arithmetic / read tree
    /// over locals, params, literals, and `this`. The accepted shape
    /// is recursive over `Unary` / `ArithBinary` / `CmpBinary` /
    /// `BitBinary` operands; everything else (`Call`, allocations,
    /// `Index` / `Field`, branches, …) returns `false`.
    ///
    /// Both `axle_sema::hir_builder::inline_trivial` (purity gate
    /// for substituting a callee body) and
    /// `axle_codegen::hir_codegen::inline_hint` (gate for tagging
    /// `alwaysinline`) consume this single predicate so adding a new
    /// `HirExprKind` variant forces the decision at one site —
    /// the previous duplicate copies were marked "must mirror" but
    /// nothing enforced it.
    pub fn is_pure_arith_leaf(&self) -> bool {
        let Some(children) = self.trivial_leaf_children() else {
            return false;
        };
        children.iter().all(|c| c.is_pure_arith_leaf())
    }

    /// Children of a trivial-leaf expression that downstream
    /// transformations (`rewrite_params_in_place`,
    /// `renumber_in_place`, …) must recurse into.
    ///
    /// Returns:
    /// - `None` — `self` is **outside** the trivial-leaf whitelist;
    ///   callers reject the whole expression.
    /// - `Some(vec![])` — pure leaf (literal / `Local` / `Param` /
    ///   `This`); no children to recurse into.
    /// - `Some(...)` — recursive case (`Unary`, `ArithBinary`,
    ///   `CmpBinary`, `BitBinary`); children to descend into.
    ///
    /// Single source of truth so a new variant joining the whitelist
    /// only needs to update one match arm here. Mirror in
    /// [`Self::trivial_leaf_children_mut`] keeps the same shape.
    pub fn trivial_leaf_children(&self) -> Option<Vec<&HirExpr>> {
        match &self.kind {
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::This => Some(Vec::new()),
            HirExprKind::Unary(u) => Some(vec![&u.operand]),
            HirExprKind::ArithBinary(ab) => Some(vec![&ab.lhs, &ab.rhs]),
            HirExprKind::CmpBinary(cb) => Some(vec![&cb.lhs, &cb.rhs]),
            HirExprKind::BitBinary(bb) => Some(vec![&bb.lhs, &bb.rhs]),
            // All other variants exit the trivial-leaf whitelist.
            // Listed explicitly so the workspace
            // `wildcard_enum_match_arm = deny` lint catches drift
            // when a new variant joins HirExprKind: the build breaks
            // until the maintainer decides whether the new shape is
            // a leaf, a parent, or non-trivial.
            HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::If(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Error => None,
        }
    }

    /// `&mut` mirror of [`Self::trivial_leaf_children`]. The returned
    /// `Vec` borrows from `self`, so callers consume children
    /// in-place without re-matching the variant.
    pub fn trivial_leaf_children_mut(&mut self) -> Option<Vec<&mut HirExpr>> {
        match &mut self.kind {
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::This => Some(Vec::new()),
            HirExprKind::Unary(u) => Some(vec![&mut u.operand]),
            HirExprKind::ArithBinary(ab) => Some(vec![&mut ab.lhs, &mut ab.rhs]),
            HirExprKind::CmpBinary(cb) => Some(vec![&mut cb.lhs, &mut cb.rhs]),
            HirExprKind::BitBinary(bb) => Some(vec![&mut bb.lhs, &mut bb.rhs]),
            // Mirror of `trivial_leaf_children`: list every
            // non-trivial variant so the deny-lint flags drift.
            HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::If(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Error => None,
        }
    }
}

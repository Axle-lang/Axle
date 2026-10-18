//! `HirExpr` classification predicates and leaf accessors — pure,
//! read-only helpers shared across sema passes and codegen so the
//! match arms that decide "is this a literal / pure leaf / trivial
//! sub-tree" live in one place.
//!
//! These answer *what shape* an expression has. The separate question — may it be
//! evaluated a second time, moved, or made to abort — is answered in
//! [`super::evaluation`], whose predicates read these accessors
//! (`is_repeatable_operand` over [`HirExpr::trivial_leaf_children`]) instead of
//! keeping a second copy of the shape match. The two modules are split by the
//! question asked, not by the syntax looked at.

use super::LiteralRef;
use crate::expr::writes::ExprWrite;
use crate::expr::{HirExpr, HirExprKind, HirLValue};
use crate::ops::CastKind;

impl HirExpr {
    /// The `i64` payload when `self` is an `IntLiteral`, else `None`.
    /// Canonical accessor so passes that test or extract an integer
    /// literal (const-fold, strength-reduce, alloc routing, …) don't
    /// each re-match `HirExprKind::IntLiteral`.
    ///
    /// A shortcut for `self.as_literal().and_then(LiteralRef::as_int)`,
    /// keeping the single `IntLiteral` match in [`super::project`].
    pub fn as_int_literal(&self) -> Option<i128> {
        self.as_literal().and_then(LiteralRef::as_int)
    }

    /// `self` with every enclosing cast removed, whatever its kind.
    ///
    /// For a question about *which binding or field a value is read from*,
    /// where a conversion changes the width and not the source. A question
    /// about the value itself must not use it: a narrowing cast changes it
    /// (the value-preserving subset is `decompose::peel_widening_int_cast`).
    pub fn peel_casts(&self) -> &HirExpr {
        let mut expr = self;
        while let HirExprKind::Cast(cast) = &expr.kind {
            expr = &cast.expr;
        }
        expr
    }

    /// `self` with every enclosing `NullableWrap` cast removed — the implicit
    /// `T` to `T?` lift sema inserts around a value stored in a nullable slot.
    /// Any other cast stops the peel.
    pub fn peel_nullable_wrap(&self) -> &HirExpr {
        let mut expr = self;
        while let HirExprKind::Cast(cast) = &expr.kind {
            if cast.kind != CastKind::NullableWrap {
                break;
            }
            expr = &cast.expr;
        }
        expr
    }

    /// The **destination** `self` stores into, or `None` when it names no
    /// destination. Canonical accessor so write-tracking passes (ownership,
    /// slot-class, escape, …) don't each re-match the mutation variants to reach
    /// the target.
    ///
    /// Narrower than "does this expression write", and deliberately: handing out
    /// an address ([`crate::ExprWrite::AddrOf`]) writes through an
    /// operand without naming a destination, so it answers `None` here. A caller
    /// tracking every write — rather than every store target — asks
    /// [`HirExprKind::write`] and handles both arms.
    ///
    /// # Why it is not its own match
    ///
    /// The classification is [`HirExprKind::write`]'s, whose match is
    /// exhaustive with no wildcard: an expression kind that starts carrying an
    /// [`HirLValue`] has to be classified there or the workspace stops
    /// compiling. Spelled here as a second `if let` chain it would have an
    /// invisible `else → None` that reads as "writes nothing" and is believed —
    /// silently wrong for exactly the one commit that adds the variant. Reading
    /// the verdict instead means this predicate inherits the exhaustiveness
    /// rather than promising to be kept in step with it.
    pub fn lvalue_write_target(&self) -> Option<&HirLValue> {
        match self.kind.write() {
            Some(ExprWrite::Place(lv)) => Some(lv),
            // Not a destination: `&x` names an operand and gives up on knowing
            // what is written through it, which is a different question.
            Some(ExprWrite::AddrOf(_)) | None => None,
        }
    }

    /// `true` when `self` is a pure-leaf reference — a `Local`,
    /// `Param`, or `SelfExpr`. A rewrite may duplicate or drop one of
    /// these without re-ordering a side effect.
    pub fn is_pure_leaf(&self) -> bool {
        matches!(
            self.kind,
            HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::SelfExpr
        )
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

    /// `true` iff `self` is a side-effect-free arithmetic / read tree over
    /// literals, scalar globals, locals, params and `self`. The accepted shape
    /// is recursive over `Unary` / `ArithBinary` / `CmpBinary` / `BitBinary`
    /// operands; everything else (`Call`, allocations, `Index` / `Field`,
    /// branches, …) returns `false`.
    ///
    /// The sema passes that need a body free of memory and effects
    /// (`hir_analyses::purity`, the `array_idioms` fission) ask this one
    /// predicate, so a new `HirExprKind` is decided at one site.
    pub fn is_pure_arith_leaf(&self) -> bool {
        let Some(children) = self.trivial_leaf_children() else {
            return false;
        };
        children.iter().all(|c| c.is_pure_arith_leaf())
    }

    /// `true` iff evaluating `self` only **reads** memory (or touches
    /// none at all) and performs no write, call, allocation, throw, or
    /// other observable effect. A superset of [`Self::is_pure_arith_leaf`]
    /// that additionally accepts field / index / deref / tuple reads.
    ///
    /// Drives `MemoryEffect::ReadOnly`: a function whose body is built
    /// exclusively from read-only expressions earns LLVM `memory(read)`.
    /// Conservative by construction — every variant outside the explicit
    /// read-only whitelist answers `false`, so claiming read-only is a
    /// sound over-approximation: the worst case is a missed optimisation
    /// (the function stays `Unknown`), never a wrong attribute. A new
    /// `HirExprKind` joining the enum trips the `wildcard_enum_match_arm`
    /// deny-lint and defaults to "not provably read-only" until a
    /// maintainer classifies it.
    pub fn is_read_only_expr(&self) -> bool {
        match &self.kind {
            // Architecturally a hint: it moves a line between cache levels and
            // stores nothing, so a body holding one is still read-only.
            HirExprKind::Prefetch(inner) => inner.is_read_only_expr(),
            // Leaves with no memory access at all.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            // A closure env read is a pure load — no write / call / alloc.
            | HirExprKind::EnvCapture(_)
            | HirExprKind::SelfExpr => true,
            // Memory reads — read-only iff the read sub-expressions are.
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => f.receiver.is_read_only_expr(),
            HirExprKind::Index(i) => i.receiver.is_read_only_expr() && i.idx.is_read_only_expr(),
            HirExprKind::Deref(inner) => inner.is_read_only_expr(),
            HirExprKind::ArrayLen(l) => l.receiver.is_read_only_expr(),
            HirExprKind::TupleAccess { base, .. } => base.is_read_only_expr(),
            // Pure combinators over read-only operands.
            HirExprKind::Unary(u) => u.operand.is_read_only_expr(),
            HirExprKind::ArithBinary(b) => b.lhs.is_read_only_expr() && b.rhs.is_read_only_expr(),
            HirExprKind::CmpBinary(b) => b.lhs.is_read_only_expr() && b.rhs.is_read_only_expr(),
            HirExprKind::BitBinary(b) => b.lhs.is_read_only_expr() && b.rhs.is_read_only_expr(),
            HirExprKind::LogicBinary(b) => b.lhs.is_read_only_expr() && b.rhs.is_read_only_expr(),
            // A cast is a value conversion — except the one that can abort:
            // reading through a trapping cast would let a caller claim
            // `memory(read)` + `willreturn` over a call that writes and exits,
            // which LLVM may then delete when its result is unused.
            HirExprKind::Cast(c) => !c.kind.is_trapping() && c.expr.is_read_only_expr(),
            // Everything else may write / call / allocate / throw, or
            // carries control flow this flat predicate does not track —
            // listed explicitly so the deny-lint forces a decision when
            // a new variant lands.
            HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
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
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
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
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Error => false,
        }
    }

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
            | HirExprKind::MallocArray(_)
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
            | HirExprKind::MallocArray(_)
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::ty::HirType;
    use crate::{
        CastKind, HirAssignExpr, HirCastExpr, HirNodeId, LocalId, ParamId, ScalarSignedness,
    };

    fn assign_to_local(id: u32) -> HirExpr {
        let value = Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        ));
        HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value,
            }),
        )
    }

    #[test]
    fn test_lvalue_write_target_assign_returns_target() {
        let e = assign_to_local(2);
        assert_eq!(
            e.lvalue_write_target().and_then(HirLValue::as_local),
            Some(LocalId::new(2))
        );
    }

    #[test]
    fn test_lvalue_write_target_non_write_returns_none() {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        assert!(e.lvalue_write_target().is_none());
    }

    fn cast_of_param(kind: CastKind) -> HirExpr {
        let operand = Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        ));
        HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I8,
            HirExprKind::Cast(HirCastExpr {
                expr: operand,
                to: HirType::I8,
                kind,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        )
    }

    /// A trapping cast calls out and exits: neither the read-only nor the
    /// argmem claim may cover it, or LLVM deletes the trap whose result is
    /// unused. The plain truncation of the same operand keeps both.
    #[test]
    fn test_read_only_predicates_refuse_a_trapping_cast() {
        let trapping = cast_of_param(CastKind::CheckedIntNarrowing);
        assert!(!trapping.is_read_only_expr());
        assert!(!trapping.is_arg_mem_read_expr());
        let plain = cast_of_param(CastKind::IntTruncation);
        assert!(plain.is_read_only_expr());
        assert!(plain.is_arg_mem_read_expr());
    }

    #[test]
    fn test_as_local_local_returns_id() {
        assert_eq!(
            HirLValue::Local(LocalId::new(5)).as_local(),
            Some(LocalId::new(5))
        );
    }

    #[test]
    fn test_as_local_param_returns_none() {
        assert!(HirLValue::Param(ParamId::new(0)).as_local().is_none());
    }

    fn global_of(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Global(crate::GlobalId::new(0)),
        )
    }

    #[test]
    fn test_trivial_leaf_children_scalar_global_is_a_leaf() {
        let mut global = global_of(HirType::I32);
        assert!(global.trivial_leaf_children().is_some_and(|c| c.is_empty()));
        assert!(global.trivial_leaf_children_mut().is_some());
    }

    /// A string global is refused exactly as a `StringLiteral` is.
    #[test]
    fn test_trivial_leaf_children_string_global_is_refused() {
        let mut global = global_of(HirType::String);
        assert!(global.trivial_leaf_children().is_none());
        assert!(global.trivial_leaf_children_mut().is_none());
    }
}

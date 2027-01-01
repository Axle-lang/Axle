//! The sub-expressions a composite expression takes its value from.
//!
//! A value-flow question ("does a borrowed read leave through this value?") has
//! to look past the construct that carries the value: the arms of a branch, the
//! tail of a block, the elements of an array literal. [`HirExpr::value_children`]
//! names them once, so each pass peels the same shapes.
//!
//! The listing is closed over the variants that *forward* a sub-value; any other
//! expression is a leaf and has no children. Both matches name every variant, so
//! a kind that forwards a sub-value has to be classified here before the
//! workspace compiles.

use crate::expr::{HirExpr, HirExprKind};
#[cfg(doc)]
use crate::stmt::HirBlock;

impl HirExpr {
    /// The sub-expressions `self` is made of as a value, or `None` when `self`
    /// is itself a leaf.
    pub fn value_children(&self) -> Option<Vec<&HirExpr>> {
        match &self.kind {
            HirExprKind::Ternary(c) => Some(vec![&c.then_expr, &c.else_expr]),
            HirExprKind::Match(m) => Some(m.arms.iter().map(|arm| &arm.body).collect()),
            HirExprKind::MatchType(m) => Some(m.arms.iter().map(|arm| &arm.body).collect()),
            HirExprKind::NullCoalesce(nc) => Some(vec![&nc.lhs, &nc.rhs]),
            HirExprKind::Block(b) => Some(b.result.as_deref().into_iter().collect()),
            HirExprKind::ArrayInit(elements) | HirExprKind::HeapArrayInit { elements, .. } => {
                Some(elements.iter().collect())
            }
            HirExprKind::Call(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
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
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => None,
        }
    }

    /// [`Self::value_children`], mutably.
    pub fn value_children_mut(&mut self) -> Option<Vec<&mut HirExpr>> {
        match &mut self.kind {
            HirExprKind::Ternary(c) => Some(vec![&mut c.then_expr, &mut c.else_expr]),
            HirExprKind::Match(m) => Some(m.arms.iter_mut().map(|arm| &mut arm.body).collect()),
            HirExprKind::MatchType(m) => Some(m.arms.iter_mut().map(|arm| &mut arm.body).collect()),
            HirExprKind::NullCoalesce(nc) => Some(vec![&mut nc.lhs, &mut nc.rhs]),
            HirExprKind::Block(b) => Some(b.result.as_deref_mut().into_iter().collect()),
            HirExprKind::ArrayInit(elements) | HirExprKind::HeapArrayInit { elements, .. } => {
                Some(elements.iter_mut().collect())
            }
            HirExprKind::Call(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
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
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => None,
        }
    }

    /// Every leaf `self`'s value can be, peeling the constructs
    /// [`Self::value_children`] names.
    pub fn value_leaves(&self) -> Vec<&HirExpr> {
        match self.value_children() {
            Some(children) => children
                .into_iter()
                .flat_map(HirExpr::value_leaves)
                .collect(),
            None => vec![self],
        }
    }

    /// [`Self::value_leaves`], where a block whose tail only carries its value
    /// past the block's releases ([`HirBlock::value_only_its_tail_reads`]) is what
    /// the binding was made from: the leaves as the source wrote them.
    pub fn value_leaves_through_carriers(&self) -> Vec<&HirExpr> {
        let carried = if let HirExprKind::Block(block) = &self.kind {
            block.value_only_its_tail_reads()
        } else {
            None
        };
        let children = match carried {
            Some(made) => Some(vec![made]),
            None => self.value_children(),
        };
        match children {
            Some(children) => children
                .into_iter()
                .flat_map(HirExpr::value_leaves_through_carriers)
                .collect(),
            None => vec![self],
        }
    }

    /// Withdraw the `branchless` stamp from every `??` `self`'s value is made
    /// of, read through casts.
    ///
    /// The stamp promises the fallback evaluates harmlessly on the present path.
    /// A pass that gives a leaf a side effect of its own (a count raised ahead of
    /// a handle) breaks that promise, and a `select` over both sides would run
    /// the effect whichever side is chosen.
    pub fn withdraw_branchless_coalesce(&mut self) {
        if let HirExprKind::NullCoalesce(nc) = &mut self.kind {
            nc.branchless = false;
        }
        if let HirExprKind::Cast(cast) = &mut self.kind {
            cast.expr.withdraw_branchless_coalesce();
        }
        if let Some(children) = self.value_children_mut() {
            for child in children {
                child.withdraw_branchless_coalesce();
            }
        }
    }

    /// Run `visit` on every leaf of `self`'s value, mutably.
    pub fn for_each_value_leaf_mut(&mut self, visit: &mut impl FnMut(&mut HirExpr)) {
        if let Some(children) = self.value_children_mut() {
            for child in children {
                child.for_each_value_leaf_mut(visit);
            }
            return;
        }
        visit(self);
    }
}

#[cfg(test)]
#[path = "value_children_tests.rs"]
mod value_children_tests;

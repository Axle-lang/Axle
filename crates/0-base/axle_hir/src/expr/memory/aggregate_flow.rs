//! How an expression hands operands to the aggregate value it builds.
//!
//! A pass that gives each stored operand a share of a counted resource (a
//! co-ownership increment) has to look through everything that carries a
//! literal to the place it is stored. [`HirExpr::aggregate_flow`] names those
//! shapes once, and its match names every variant, so a kind that builds an
//! aggregate or forwards one has to be classified here before the workspace
//! compiles.

use crate::expr::{HirExpr, HirExprKind};

/// What an expression does with the operands it is made of.
#[derive(Debug)]
pub enum AggregateFlow<'a> {
    /// Stores each operand into a value it builds: an `EnumCtor` payload, a
    /// struct literal's fields.
    Stores(Vec<&'a HirExpr>),
    /// Hands one sub-value through unchanged: a cast, an assignment's value.
    Forwards(&'a HirExpr),
    /// Chooses among sub-values at run time; [`HirExpr::as_control_flow`]
    /// enumerates the branches.
    Branching,
    /// Builds no aggregate out of operands of its own.
    Leaf,
}

impl HirExpr {
    /// The [`AggregateFlow`] of `self`.
    pub fn aggregate_flow(&self) -> AggregateFlow<'_> {
        match &self.kind {
            HirExprKind::EnumCtor { payload, .. } => {
                AggregateFlow::Stores(payload.iter().collect())
            }
            HirExprKind::StructInit(literal) => {
                AggregateFlow::Stores(literal.fields.iter().map(|field| &field.value).collect())
            }
            HirExprKind::Cast(cast) => AggregateFlow::Forwards(&cast.expr),
            HirExprKind::Assign(assign) => AggregateFlow::Forwards(&assign.value),
            HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_) => AggregateFlow::Branching,
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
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
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => AggregateFlow::Leaf,
        }
    }

    /// The operands the value `self` builds keeps a pointer to: the elements and
    /// fields of an aggregate, and the arguments of an allocation, which its
    /// constructor exists to store. Empty for every other expression.
    pub fn kept_operands(&self) -> Vec<&HirExpr> {
        match &self.kind {
            HirExprKind::StructInit(literal) => {
                literal.fields.iter().map(|field| &field.value).collect()
            }
            HirExprKind::EnumCtor { payload, .. } => payload.iter().collect(),
            HirExprKind::ArrayInit(elements)
            | HirExprKind::TupleInit(elements)
            | HirExprKind::HeapArrayInit { elements, .. } => elements.iter().collect(),
            HirExprKind::ArrayRepeat { value, .. } => vec![value],
            HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_) => {
                self.allocation_args().unwrap_or_default().iter().collect()
            }
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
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
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error
            | HirExprKind::Cast(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{HirFieldInit, HirStructInit};

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    #[test]
    fn test_aggregate_flow_struct_literal_stores_its_field_values() {
        let literal = expr(HirExprKind::StructInit(HirStructInit {
            ty: TypeId::new(1),
            fields: vec![HirFieldInit {
                index: 0,
                value: expr(HirExprKind::IntLiteral(1)),
                span: Span::dummy(),
            }],
            name_span: Span::dummy(),
        }));
        assert!(
            matches!(literal.aggregate_flow(), AggregateFlow::Stores(operands) if operands.len() == 1)
        );
    }

    #[test]
    fn test_aggregate_flow_a_literal_is_a_leaf() {
        let literal = expr(HirExprKind::IntLiteral(1));
        assert!(matches!(literal.aggregate_flow(), AggregateFlow::Leaf));
    }
}

//! How an expression hands operands to the aggregate value it builds.
//!
//! A pass that gives each stored operand a share of a counted resource (a
//! co-ownership increment) has to look through everything that carries a
//! literal to the place it is stored. [`HirExpr::aggregate_flow`] names those
//! shapes once, and its match names every variant, so a kind that builds an
//! aggregate or forwards one has to be classified here before the workspace
//! compiles.

use axle_hir_core::ids::LocalId;

use crate::expr::{HirArraySegment, HirExpr, HirExprKind, HirFieldInit};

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
    /// The locals whose storage the struct literals `self` can be hold: each
    /// name written in a field, nested literals included.
    ///
    /// A strong `Shared` is left out: the field raises a count of its own, and
    /// the name keeps the one it had.
    pub fn locals_held_by_literals(&self) -> Vec<LocalId> {
        self.value_leaves_through_casts()
            .into_iter()
            .flat_map(HirExpr::literal_fields)
            .filter(|field| !field.value.ty.is_strong_refcounted())
            .flat_map(|field| match field.value.peel_to_local() {
                Some(local) => vec![local],
                None => field.value.locals_held_by_literals(),
            })
            .collect()
    }

    /// The fields `self` writes when it is a struct literal, none otherwise.
    fn literal_fields(&self) -> &[HirFieldInit] {
        let HirExprKind::StructInit(literal) = &self.kind else {
            return &[];
        };
        &literal.fields
    }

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

    /// Run `visit` on every operand an aggregate built inside `self` stores, an
    /// outer operand before the ones its own literal stores.
    ///
    /// Follows [`Self::aggregate_flow`], so the operands it reaches are the ones
    /// that classification names.
    pub fn for_each_stored_operand_mut(&mut self, visit: &mut impl FnMut(&mut HirExpr)) {
        if matches!(self.aggregate_flow(), AggregateFlow::Leaf) {
            return;
        }
        if let Some(paths) = self.value_children_mut() {
            for path in paths {
                path.for_each_stored_operand_mut(visit);
            }
            return;
        }
        if let HirExprKind::Cast(cast) = &mut self.kind {
            cast.expr.for_each_stored_operand_mut(visit);
        }
        if let HirExprKind::Assign(assign) = &mut self.kind {
            assign.value.for_each_stored_operand_mut(visit);
        }
        if let HirExprKind::EnumCtor { payload, .. } = &mut self.kind {
            for operand in payload {
                visit(operand);
                operand.for_each_stored_operand_mut(visit);
            }
        }
        if let HirExprKind::StructInit(literal) = &mut self.kind {
            for field in &mut literal.fields {
                visit(&mut field.value);
                field.value.for_each_stored_operand_mut(visit);
            }
        }
    }

    /// The operands the value `self` builds keeps a pointer to: the elements and
    /// fields of an aggregate, the elements a concatenation adds and the arrays whose
    /// slots it copies, and the arguments of an allocation, which its constructor
    /// exists to store. Empty for every other expression.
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
            HirExprKind::ArrayConcat { segments, .. } => {
                segments.iter().map(HirArraySegment::inner).collect()
            }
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
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirStructInit;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    #[test]
    fn test_aggregate_flow_struct_literal_stores_its_field_values() {
        let literal = expr(HirExprKind::StructInit(HirStructInit {
            ty: TypeId::new(1),
            fields: vec![HirFieldInit {
                index: FieldIndex::new(0),
                value: expr(HirExprKind::IntLiteral(1)),
                span: Span::dummy(),
            }],
            name_span: Span::dummy(),
        }));
        assert!(
            matches!(literal.aggregate_flow(), AggregateFlow::Stores(operands) if operands.len() == 1)
        );
    }

    fn literal_of(values: Vec<HirExpr>) -> HirExpr {
        let fields = values
            .into_iter()
            .enumerate()
            .map(|(index, value)| HirFieldInit {
                index: FieldIndex::at(index),
                value,
                span: Span::dummy(),
            })
            .collect();
        expr(HirExprKind::StructInit(HirStructInit {
            ty: TypeId::new(1),
            fields,
            name_span: Span::dummy(),
        }))
    }

    fn number(value: i64) -> HirExpr {
        expr(HirExprKind::IntLiteral(value.into()))
    }

    fn stored_operands_of(mut value: HirExpr) -> usize {
        let mut seen = 0;
        value.for_each_stored_operand_mut(&mut |_| seen += 1);
        seen
    }

    fn name(local: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(local)),
        )
    }

    #[test]
    fn test_locals_held_by_literals_reaches_a_nested_literal() {
        let inner = literal_of(vec![name(2, HirType::I32), number(1)]);
        let outer = literal_of(vec![name(1, HirType::I32), inner]);
        assert_eq!(
            outer.locals_held_by_literals(),
            vec![LocalId::new(1), LocalId::new(2)]
        );
    }

    #[test]
    fn test_locals_held_by_literals_leaves_a_counted_handle_out() {
        let shared = HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))));
        let literal = literal_of(vec![name(1, shared)]);
        assert!(literal.locals_held_by_literals().is_empty());
    }

    #[test]
    fn test_locals_held_by_literals_a_bare_name_is_no_literal() {
        assert!(name(1, HirType::I32).locals_held_by_literals().is_empty());
    }

    #[test]
    fn test_for_each_stored_operand_mut_visits_every_field_of_a_literal() {
        assert_eq!(
            stored_operands_of(literal_of(vec![number(1), number(2)])),
            2
        );
    }

    /// The outer operand and the one its own literal stores are both stored.
    #[test]
    fn test_for_each_stored_operand_mut_reaches_a_nested_literal() {
        let nested = literal_of(vec![literal_of(vec![number(1)])]);
        assert_eq!(stored_operands_of(nested), 2);
    }

    #[test]
    fn test_for_each_stored_operand_mut_visits_nothing_of_a_plain_value() {
        assert_eq!(stored_operands_of(number(1)), 0);
    }

    #[test]
    fn test_aggregate_flow_a_literal_is_a_leaf() {
        let literal = expr(HirExprKind::IntLiteral(1));
        assert!(matches!(literal.aggregate_flow(), AggregateFlow::Leaf));
    }
}

#[cfg(test)]
#[path = "aggregate_flow_tests.rs"]
mod aggregate_flow_tests;

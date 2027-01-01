//! The fields and the locals a value can be read from, seen through the branches that
//! carry it.
//!
//! A value-flow question about a field ("does a view of it outlive the
//! expression?") has to follow the value through the construct that selects
//! it: a ternary, a `match`, a `??`, a block tail. [`HirExpr::value_leaves`]
//! names those constructs; this adds the casts that only retype a leaf, and the
//! one classifier that says which `(class, field)` a leaf reads, so every
//! consumer asks the same question of the same leaves.
//!
//! ```text
//!  c ? t : (d ? o.f : make())      locals: t      fields: o.f
//! ```

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::FieldSlot;

use crate::expr::{HirExpr, HirExprKind, HirFieldExpr, PlaceRef};

impl HirExpr {
    /// The field this expression reads when, seen through casts, it is a
    /// whole-field read (`obj.f`, `obj?.f`); `None` for every other place and
    /// for a non-place.
    pub fn whole_field_read(&self) -> Option<&HirFieldExpr> {
        match self.peel_casts().as_place()? {
            PlaceRef::Field(field) | PlaceRef::SafeField(field) => Some(field),
            PlaceRef::Local(_)
            | PlaceRef::Param(_)
            | PlaceRef::Global(_)
            | PlaceRef::Index(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::SelfExpr
            | PlaceRef::TupleAccess { .. } => None,
        }
    }

    /// The slot of [`Self::whole_field_read`].
    pub fn whole_field_key(&self) -> Option<FieldSlot> {
        Some(self.whole_field_read()?.slot())
    }

    /// Every leaf `self`'s value can be, peeling the branching constructs of
    /// [`Self::value_children`] and the casts around each of them.
    ///
    /// The block of an array literal is a leaf: its tail names the buffer the
    /// block made, and that name is no value the program had before.
    pub fn value_leaves_through_casts(&self) -> Vec<&HirExpr> {
        let carrier = self.peel_casts();
        if carrier.is_an_array_literal_block() {
            return vec![carrier];
        }
        match carrier.value_children() {
            Some(children) => children
                .into_iter()
                .flat_map(HirExpr::value_leaves_through_casts)
                .collect(),
            None => vec![carrier],
        }
    }

    /// The values a place given `self` comes to hold: every leaf `self`'s value can
    /// be, a literal standing for what its fields, its elements or its payload are given.
    ///
    /// ```text
    ///  self.t = n                         n
    ///  self.t = (n, 1)                    n, 1
    ///  self.t = c ? Pair { a: n } : m     n, m
    ///  self.e = Event::Of(n)              n
    /// ```
    ///
    /// A cast around a literal retypes the whole and changes nothing it was given.
    pub fn values_put_in_place(&self) -> Vec<&HirExpr> {
        self.value_leaves()
            .into_iter()
            .flat_map(|leaf| match leaf.peel_casts().aggregate_literal_parts() {
                Some(parts) => parts
                    .into_iter()
                    .flat_map(HirExpr::values_put_in_place)
                    .collect(),
                None => vec![leaf],
            })
            .collect()
    }

    /// What the fields of a struct, a tuple or an enum literal are given; `None` for
    /// anything else, the elements of an array being [`Self::value_children`]'s.
    // Any other kind is one value, held whole.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn aggregate_literal_parts(&self) -> Option<Vec<&HirExpr>> {
        match &self.kind {
            HirExprKind::StructInit(init) => {
                Some(init.fields.iter().map(|field| &field.value).collect())
            }
            HirExprKind::TupleInit(values)
            | HirExprKind::EnumCtor {
                payload: values, ..
            } => Some(values.iter().collect()),
            _ => None,
        }
    }

    /// Everything a literal holds: [`Self::aggregate_literal_parts`], and the elements of an
    /// array literal. `None` for anything else.
    // Any other kind is left to the door of the aggregates.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn literal_contents(&self) -> Option<Vec<&HirExpr>> {
        match &self.kind {
            HirExprKind::ArrayInit(elements) | HirExprKind::HeapArrayInit { elements, .. } => {
                Some(elements.iter().collect())
            }
            _ => self.aggregate_literal_parts(),
        }
    }

    /// The slot of every leaf of `self`'s value that is a whole-field read.
    pub fn field_leaf_keys(&self) -> Vec<FieldSlot> {
        self.value_leaves_through_casts()
            .into_iter()
            .filter_map(HirExpr::whole_field_key)
            .collect()
    }

    /// The locals `self`'s value may be: the one it names, or those the paths of a
    /// choice end in. One evaluation yields one of them, so a name two paths end in
    /// counts once.
    ///
    /// An array literal is a value of its own, whatever its elements name.
    pub fn local_leaves(&self) -> HashSet<LocalId> {
        let carrier = self.peel_transparent();
        if !carrier.is_branching_value() {
            return carrier.peel_to_local().into_iter().collect();
        }
        carrier
            .value_children()
            .into_iter()
            .flatten()
            .flat_map(HirExpr::local_leaves)
            .collect()
    }

    /// The locals a choice may yield, `c ? a : b`; none for a value that chooses nothing.
    pub fn locals_chosen(&self) -> HashSet<LocalId> {
        match self.peel_transparent().is_branching_value() {
            true => self.local_leaves(),
            false => HashSet::new(),
        }
    }
}

impl HirFieldExpr {
    /// The storage this access reads or writes.
    pub fn slot(&self) -> FieldSlot {
        FieldSlot {
            origin: self.origin,
            index: self.index,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::positions::{FieldIndex, VariantIndex};
    use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};

    use super::*;
    use crate::expr::{HirCastExpr, HirConditional, HirMatch, HirMatchArm, HirNullCoalesce};
    use crate::pattern::HirPattern;
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    const OWNER: TypeId = TypeId::new(1);
    const FIRST: FieldIndex = FieldIndex::new(0);
    const SECOND: FieldIndex = FieldIndex::new(1);

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn slot(index: FieldIndex) -> FieldSlot {
        FieldSlot {
            origin: OWNER,
            index,
        }
    }

    fn local() -> HirExpr {
        node(HirType::I32, HirExprKind::Local(LocalId::new(0)))
    }

    /// `{ let buffer = []; buffer }`, what an array literal of pointers lowers to.
    fn array_literal() -> HirExpr {
        let array = HirType::Array {
            elem: Box::new(HirType::String),
            size: ArraySize::Dynamic,
        };
        let buffer = HirVariableDecl {
            local: LocalId::new(3),
            name: "buffer".to_string(),
            ty: array.clone(),
            init: Some(node(array.clone(), HirExprKind::ArrayInit(Vec::new()))),
            mutability: Mutability::Immutable,
        };
        let made = HirStmt::new(HirStmtKind::VariableDecl(buffer), Span::dummy());
        let yielded = node(array.clone(), HirExprKind::Local(LocalId::new(3)));
        let block = HirBlock::with_result(vec![made], yielded, Span::dummy());
        node(array, HirExprKind::Block(Box::new(block)))
    }

    /// The name the literal's block ends in is its own, under a branch too.
    #[test]
    fn test_value_leaves_through_casts_an_array_literal_is_one_leaf() {
        let literal = array_literal();
        let [leaf] = literal.value_leaves_through_casts()[..] else {
            panic!("a literal is one leaf");
        };
        assert!(std::ptr::eq(leaf, &literal));

        let choice = node(
            HirType::I32,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(local()),
                then_expr: Box::new(array_literal()),
                else_expr: Box::new(local()),
            }),
        );
        let leaves = choice.value_leaves_through_casts();
        assert!(
            matches!(leaves[0].kind, HirExprKind::Block(_)),
            "{leaves:?}"
        );
        assert!(
            matches!(leaves[1].kind, HirExprKind::Local(_)),
            "{leaves:?}"
        );
    }

    fn field(index: FieldIndex) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::Field(HirFieldExpr::new(Box::new(local()), index, OWNER)),
        )
    }

    fn cast(inner: HirExpr) -> HirExpr {
        node(
            HirType::I64,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(inner),
                to: HirType::I64,
                kind: CastKind::NullableWrap,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        )
    }

    fn ternary(then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(local()),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }),
        )
    }

    #[test]
    fn test_values_put_in_place_opens_literals_and_choices_at_any_depth() {
        let tuple = |values| node(HirType::I32, HirExprKind::TupleInit(values));
        let nested = tuple(vec![
            field(FIRST),
            ternary(tuple(vec![field(SECOND)]), local()),
        ]);

        let held = nested.values_put_in_place();

        let keys: Vec<_> = held.iter().map(|value| value.whole_field_key()).collect();
        assert_eq!(keys, [Some(slot(FIRST)), Some(slot(SECOND)), None]);
        assert!(matches!(held[2].kind, HirExprKind::Local(_)), "{held:?}");
    }

    #[test]
    fn test_values_put_in_place_opens_a_payload_and_the_elements_of_an_array() {
        let elements = HirExprKind::ArrayInit(vec![field(FIRST), field(SECOND)]);
        let payload = HirExprKind::EnumCtor {
            enum_ty: OWNER,
            variant_index: VariantIndex::new(0),
            discriminant: 0,
            payload: vec![node(HirType::I32, elements)],
        };
        let event = node(HirType::I32, payload);
        let held = event.values_put_in_place();
        let keys: Vec<_> = held.iter().map(|value| value.whole_field_key()).collect();
        assert_eq!(keys, [Some(slot(FIRST)), Some(slot(SECOND))]);
    }

    #[test]
    fn test_whole_field_key_reads_through_casts() {
        assert_eq!(
            cast(cast(field(FIRST))).whole_field_key(),
            Some(slot(FIRST))
        );
    }

    #[test]
    fn test_whole_field_key_of_a_local_is_none() {
        assert_eq!(local().whole_field_key(), None);
    }

    #[test]
    fn test_field_leaf_keys_follow_both_branches_of_a_ternary() {
        let choice = ternary(field(FIRST), field(SECOND));
        assert_eq!(choice.field_leaf_keys(), vec![slot(FIRST), slot(SECOND)]);
    }

    #[test]
    fn test_field_leaf_keys_see_a_cast_around_a_branch_and_around_a_leaf() {
        let choice = cast(ternary(cast(field(FIRST)), local()));
        assert_eq!(choice.field_leaf_keys(), vec![slot(FIRST)]);
    }

    #[test]
    fn test_field_leaf_keys_follow_a_null_coalesce() {
        let coalesce = node(
            HirType::I32,
            HirExprKind::NullCoalesce(HirNullCoalesce {
                lhs: Box::new(local()),
                rhs: Box::new(field(SECOND)),
                branchless: false,
            }),
        );
        assert_eq!(coalesce.field_leaf_keys(), vec![slot(SECOND)]);
    }

    #[test]
    fn test_field_leaf_keys_follow_every_match_arm() {
        let arm = |body: HirExpr| HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body,
            span: Span::dummy(),
        };
        let arms = node(
            HirType::I32,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(local()),
                arms: vec![arm(field(FIRST)), arm(local()), arm(field(SECOND))],
            }),
        );
        assert_eq!(arms.field_leaf_keys(), vec![slot(FIRST), slot(SECOND)]);
    }

    /// A name inside a field read is where the field sits, not a value the choice yields.
    #[test]
    fn test_local_leaves_name_what_each_path_yields_and_nothing_it_reads_through() {
        let named = local().local_leaves();
        let choice = cast(ternary(cast(local()), ternary(field(FIRST), local())));
        assert_eq!(named.len(), 1);
        assert_eq!(choice.local_leaves(), named, "two paths, one name");
        assert_eq!(choice.locals_chosen(), named);
        assert!(local().locals_chosen().is_empty(), "one name, no choice");
        assert!(field(FIRST).local_leaves().is_empty());
        let literal = node(HirType::I32, HirExprKind::ArrayInit(vec![local()]));
        assert!(literal.local_leaves().is_empty());
    }

    #[test]
    fn test_field_leaf_keys_of_a_plain_leaf_without_a_field_is_empty() {
        assert!(local().field_leaf_keys().is_empty());
    }
}

#[cfg(test)]
#[path = "field_leaves_tests.rs"]
mod field_leaves_tests;

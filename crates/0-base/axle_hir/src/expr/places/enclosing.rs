//! What a value is read out of: `s.head` for `s.head.next`.
//!
//! Replacing `s.head` releases the object `next` was read from, and `next` with it.
//! Whoever keeps the value therefore depends on every holder on the way to it, not
//! only on the field it was read from.
//!
//! ```text
//!  s.head.kids[0]          read out of  s.head, s          the element itself
//!  s.head.kids[0].next     read out of  s.head.kids[0], s.head.kids, s.head, s
//! ```

use crate::expr::{HirExpr, PlaceStep};

impl HirExpr {
    /// The expressions whose value holds the one this place is read out of, nearest
    /// first and the root last. Empty for anything but a place read out of another.
    ///
    /// An element is not said to be read out of its own array: it may move to
    /// another array while the buffer is replaced (`bigger[i] = old[i]`), and the
    /// element proofs own that question. What lies inside an element has no such
    /// proof, so the array holds it.
    pub fn enclosing_values(&self) -> Vec<&HirExpr> {
        let mut enclosing = Vec::new();
        let mut at = self.peel_casts();
        if let Some(PlaceStep::Index(element)) = at.place_step() {
            at = element.receiver.peel_casts();
        }
        while let Some(step) = at.place_step() {
            at = step.inner().peel_casts();
            enclosing.push(at);
        }
        enclosing
    }

    /// What a chain of field reads starts from, `self` when it reads no field: `s` for
    /// `s.head.next`, `f(s)` for `f(s).next`, and `s.kids[0]` for `s.kids[0].next`.
    pub fn root_of_fields(&self) -> &HirExpr {
        let mut at = self.peel_object_casts();
        while let Some(PlaceStep::Field(field) | PlaceStep::SafeField(field)) = at.place_step() {
            at = field.receiver.peel_object_casts();
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, HirLenSource};

    use crate::expr::{HirExpr, HirExprKind, HirFieldExpr, HirIndexExpr};

    const HEAD: FieldIndex = FieldIndex::new(1);
    const NEXT: FieldIndex = FieldIndex::new(2);
    const KIDS: FieldIndex = FieldIndex::new(3);

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn root() -> HirExpr {
        node(HirExprKind::Local(LocalId::new(0)))
    }

    fn field(receiver: HirExpr, index: FieldIndex) -> HirExpr {
        let read = HirFieldExpr::new(Box::new(receiver), index, TypeId::new(1));
        node(HirExprKind::Field(read))
    }

    fn first_slot_of(array: HirExpr) -> HirExpr {
        let index = node(HirExprKind::IntLiteral(0));
        node(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(array),
            idx: Box::new(index),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }))
    }

    /// The field each enclosing value reads, `None` for the root and an element.
    fn fields_around(value: &HirExpr) -> Vec<Option<FieldIndex>> {
        let slot_of = |holder: &&HirExpr| holder.whole_field_key().map(|slot| slot.index);
        value.enclosing_values().iter().map(slot_of).collect()
    }

    #[test]
    fn test_enclosing_values_of_a_deep_field_are_its_holders_nearest_first() {
        let deep = field(field(field(root(), HEAD), NEXT), NEXT);
        assert_eq!(fields_around(&deep), [Some(NEXT), Some(HEAD), None]);
    }

    #[test]
    fn test_enclosing_values_of_an_element_leave_out_its_array() {
        let slot = first_slot_of(field(field(root(), HEAD), KIDS));
        assert_eq!(fields_around(&slot), [Some(HEAD), None]);
    }

    #[test]
    fn test_enclosing_values_of_a_field_of_an_element_keep_the_array() {
        let inside = field(first_slot_of(field(root(), KIDS)), NEXT);
        assert_eq!(fields_around(&inside), [None, Some(KIDS), None]);
    }

    #[test]
    fn test_enclosing_values_of_a_name_are_empty() {
        assert!(root().enclosing_values().is_empty());
    }

    #[test]
    fn test_root_of_fields_stops_at_the_first_value_that_is_no_field() {
        let starts_at_the_name = [root(), field(field(root(), HEAD), NEXT)];
        for value in starts_at_the_name {
            assert!(value.root_of_fields().peel_to_local().is_some());
        }
        let slot = first_slot_of(field(root(), KIDS));
        for value in [slot.clone(), field(slot, NEXT)] {
            assert!(matches!(value.root_of_fields().kind, HirExprKind::Index(_)));
        }
    }
}

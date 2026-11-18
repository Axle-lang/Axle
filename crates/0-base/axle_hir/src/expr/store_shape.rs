//! What one store can change in memory a caller of the storing function sees.
//!
//! # Pipeline role
//!
//! A callee's write summary (`axle_hir_facts::call::writes`) files every store
//! of a body by the reach it has outside the frame. A store's reach is a
//! property of its place and of the value written, never of which pass asks,
//! so the classification lives here, on the place.
//!
//! # Which way it errs
//!
//! [`StoreShape::Unbounded`] is the answer for every place this module cannot
//! bound: a store through a pointer (a `Deref`, or a field or an index on a raw
//! pointer) can address any byte, an array header included, and a non-scalar
//! stored into a field or an element may replace the array, or the struct
//! holding one, that the caller reads.

use super::writes::ExprWrite;
use super::{HirExprKind, HirLValue};
use crate::ids::ParamId;
use crate::ty::HirType;
use crate::verdict::FieldSlot;

/// The reach of one store outside the storing frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreShape {
    /// Rebinds a local of the frame, or a place that failed to lower.
    OwnLocal,
    /// Rebinds a parameter. The callee's own copy unless the parameter is
    /// passed by address, which only its declaration says.
    Parameter(ParamId),
    /// A scalar into a field of a class object: it cannot move an array (an
    /// array lives behind a pointer slot, and a scalar is not one), and the
    /// slot it fills is named so a reader can ask its own facts against it.
    ScalarField(FieldSlot),
    /// A scalar into an element of an array-typed place: inside the buffer,
    /// above the `[capacity | length]` header.
    ScalarElement,
    /// Anything else.
    Unbounded,
}

impl HirLValue {
    /// The reach of a store into this place. `stored` is the type of the value
    /// written, or `None` for an increment, whose operand is numeric by
    /// construction.
    pub fn store_shape(&self, stored: Option<&HirType>) -> StoreShape {
        let scalar = stored.is_none_or(HirType::is_value_primitive);
        match self {
            HirLValue::Local(_) | HirLValue::Error => StoreShape::OwnLocal,
            HirLValue::Param(id) => StoreShape::Parameter(*id),
            HirLValue::Field {
                receiver,
                index,
                origin,
                ..
            } => {
                if scalar && receiver.ty.names_class_object() {
                    StoreShape::ScalarField(FieldSlot {
                        origin: *origin,
                        index: *index,
                    })
                } else {
                    StoreShape::Unbounded
                }
            }
            HirLValue::Index { receiver, .. } => {
                if scalar && receiver.ty.is_array() {
                    StoreShape::ScalarElement
                } else {
                    StoreShape::Unbounded
                }
            }
            HirLValue::Deref(_) => StoreShape::Unbounded,
        }
    }
}

impl HirExprKind {
    /// The reach of the store this node makes, or `None` when the node itself
    /// stores nothing — an address handed out is a write channel, not a store,
    /// and is the reader's to judge.
    ///
    /// Read off [`HirExprKind::write`], the exhaustive list of what writes; a
    /// store kind whose value this method cannot type is `Unbounded`.
    pub fn store_shape(&self) -> Option<StoreShape> {
        let ExprWrite::Place(target) = self.write()? else {
            return None;
        };
        let shape = if let HirExprKind::Assign(assign) = self {
            target.store_shape(Some(&assign.value.ty))
        } else if let HirExprKind::Compound(compound) = self {
            target.store_shape(Some(&compound.value.ty))
        } else if let HirExprKind::IncDec(_) = self {
            target.store_shape(None)
        } else {
            StoreShape::Unbounded
        };
        Some(shape)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::{AccessBytes, HirExpr};
    use crate::ids::{HirNodeId, TypeId};
    use crate::ty::ArraySize;

    const CLASS: TypeId = TypeId::new(3);

    fn expr(ty: HirType) -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::NullLiteral,
        ))
    }

    fn field_of(receiver: HirType) -> HirLValue {
        HirLValue::Field {
            receiver: expr(receiver),
            index: 2,
            origin: CLASS,
            bytes: AccessBytes::default(),
        }
    }

    fn element_of(receiver: HirType) -> HirLValue {
        HirLValue::Index {
            receiver: expr(receiver),
            idx: expr(HirType::I64),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: AccessBytes::default(),
        }
    }

    fn dynamic_array() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    fn object() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(CLASS)))
    }

    #[test]
    fn test_store_shape_scalar_into_a_class_field_names_its_slot() {
        assert_eq!(
            field_of(object()).store_shape(Some(&HirType::I64)),
            StoreShape::ScalarField(FieldSlot {
                origin: CLASS,
                index: 2
            })
        );
        assert_eq!(
            field_of(object()).store_shape(None),
            StoreShape::ScalarField(FieldSlot {
                origin: CLASS,
                index: 2
            }),
            "an increment stores a number"
        );
    }

    /// `self.data = grown`: the array every holder of the object reads moves.
    #[test]
    fn test_store_shape_array_into_a_field_is_unbounded() {
        assert_eq!(
            field_of(object()).store_shape(Some(&dynamic_array())),
            StoreShape::Unbounded
        );
    }

    /// A raw pointer carries no claim about the bytes behind it.
    #[test]
    fn test_store_shape_field_or_element_through_a_raw_pointer_is_unbounded() {
        assert_eq!(
            field_of(HirType::Ptr(None)).store_shape(Some(&HirType::I32)),
            StoreShape::Unbounded
        );
        assert_eq!(
            element_of(HirType::Ptr(None)).store_shape(Some(&HirType::I32)),
            StoreShape::Unbounded
        );
        assert_eq!(
            HirLValue::Deref(expr(HirType::Ptr(None))).store_shape(Some(&HirType::I32)),
            StoreShape::Unbounded
        );
    }

    #[test]
    fn test_store_shape_scalar_element_of_an_array_stays_inside_the_buffer() {
        assert_eq!(
            element_of(dynamic_array()).store_shape(Some(&HirType::I32)),
            StoreShape::ScalarElement
        );
        assert_eq!(
            element_of(dynamic_array()).store_shape(Some(&HirType::String)),
            StoreShape::Unbounded,
            "a string element owns a buffer the store may release"
        );
    }

    #[test]
    fn test_store_shape_bindings_are_named_not_bounded() {
        assert_eq!(
            HirLValue::Local(crate::ids::LocalId::new(0)).store_shape(Some(&dynamic_array())),
            StoreShape::OwnLocal
        );
        assert_eq!(
            HirLValue::Param(ParamId::new(1)).store_shape(Some(&dynamic_array())),
            StoreShape::Parameter(ParamId::new(1))
        );
    }

    #[test]
    fn test_names_class_object_refuses_a_raw_pointer_and_an_array() {
        assert!(object().names_class_object());
        assert!(HirType::User(CLASS).names_class_object());
        assert!(!HirType::Ptr(None).names_class_object());
        assert!(!dynamic_array().names_class_object());
        assert!(!HirType::HeapOwned(Box::new(HirType::I32)).names_class_object());
    }
}

//! The owning places a class instance can be stored into or read out of.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::SharingWitnessKind;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

/// A place that holds a class instance for as long as its container lives.
///
/// Locals are not listed: a local array's per-slot teardown is emitted only when
/// nothing else reaches its objects, so an alias there leaks instead of
/// releasing twice.
#[derive(Debug, Clone, Copy)]
pub(super) enum OwningPlace {
    /// A field of a class: `origin` is the class that declares it.
    Field { origin: TypeId, index: FieldIndex },
    /// A slot of the array a field holds.
    Element,
    /// The result of a call the callee is not proven to hand over.
    CallResult,
    /// A value read from somewhere the pass does not track.
    Unproven,
}

/// Two reads name one place only when they are the same *field*.
///
/// An element never equals another element, not even of the same array: two
/// slots are two holders of whatever they point at.
impl PartialEq for OwningPlace {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                OwningPlace::Field { origin, index },
                OwningPlace::Field {
                    origin: other_origin,
                    index: other_index,
                },
            ) => origin == other_origin && index == other_index,
            (OwningPlace::Field { .. }, _)
            | (OwningPlace::Element, _)
            | (OwningPlace::CallResult, _)
            | (OwningPlace::Unproven, _) => false,
        }
    }
}

impl OwningPlace {
    /// The owning place an assignment writes, if it writes one.
    pub(super) fn written_by(target: &HirLValue) -> Option<OwningPlace> {
        match target {
            HirLValue::Field { origin, index, .. } => Some(OwningPlace::Field {
                origin: *origin,
                index: *index,
            }),
            HirLValue::Index { receiver, .. } => OwningPlace::element_of_field(receiver),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {
                None
            }
        }
    }

    /// The owning place `value` reads, if it reads one.
    pub(super) fn read_by(value: &HirExpr) -> Option<OwningPlace> {
        let value = value.peel_transparent();
        if let HirExprKind::Field(field) = &value.kind {
            return Some(OwningPlace::Field {
                origin: field.origin,
                index: field.index,
            });
        }
        if let HirExprKind::Index(index) = &value.kind {
            return OwningPlace::element_of_field(&index.receiver);
        }
        None
    }

    /// What a store reading this place shows.
    pub(super) fn witness_kind(self) -> SharingWitnessKind {
        match self {
            OwningPlace::Field { .. } => SharingWitnessKind::FieldStore,
            OwningPlace::Element => SharingWitnessKind::ElementStore,
            OwningPlace::CallResult => SharingWitnessKind::UnprovenCallResult,
            OwningPlace::Unproven => SharingWitnessKind::UnprovenValue,
        }
    }

    fn element_of_field(receiver: &HirExpr) -> Option<OwningPlace> {
        matches!(receiver.peel_transparent().kind, HirExprKind::Field(_))
            .then_some(OwningPlace::Element)
    }
}

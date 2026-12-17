//! The scalar types a vector lane can hold, in the engine's vocabulary and back.
//!
//! One bijection between `HirType` / `VectorElem` and the engine's
//! `Lane`, read by both doors so a lane cannot mean one thing going in and
//! another coming out.

use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorElem;

use axle_sema_kernel::vectorize::{Lane, LaneClass};

/// The lane a scalar type holds, or `None` for a type with no vector lane.
pub(super) fn of_type(ty: &HirType) -> Option<Lane> {
    VectorElem::from_hir_type(ty).map(of_elem)
}

/// The lane of a vector element kind.
pub(super) fn of_elem(elem: VectorElem) -> Lane {
    let class = match (elem.is_float(), elem.is_signed()) {
        (true, _) => LaneClass::Float,
        (false, true) => LaneClass::Signed,
        (false, false) => LaneClass::Unsigned,
    };
    Lane {
        bits: elem.bits(),
        class,
    }
}

/// The vector element kind of a lane, or `None` for a width no element has.
pub(super) fn elem_of(lane: Lane) -> Option<VectorElem> {
    match (lane.class, lane.bits) {
        (LaneClass::Signed, 8) => Some(VectorElem::I8),
        (LaneClass::Signed, 16) => Some(VectorElem::I16),
        (LaneClass::Signed, 32) => Some(VectorElem::I32),
        (LaneClass::Signed, 64) => Some(VectorElem::I64),
        (LaneClass::Unsigned, 8) => Some(VectorElem::U8),
        (LaneClass::Unsigned, 16) => Some(VectorElem::U16),
        (LaneClass::Unsigned, 32) => Some(VectorElem::U32),
        (LaneClass::Unsigned, 64) => Some(VectorElem::U64),
        (LaneClass::Float, 32) => Some(VectorElem::F32),
        (LaneClass::Float, 64) => Some(VectorElem::F64),
        (LaneClass::Signed | LaneClass::Unsigned | LaneClass::Float, _) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lane_round_trips_every_vector_element() {
        for elem in [
            VectorElem::I8,
            VectorElem::I16,
            VectorElem::I32,
            VectorElem::I64,
            VectorElem::U8,
            VectorElem::U16,
            VectorElem::U32,
            VectorElem::U64,
            VectorElem::F32,
            VectorElem::F64,
        ] {
            assert_eq!(elem_of(of_elem(elem)), Some(elem), "{elem:?}");
        }
    }

    #[test]
    fn test_lane_of_type_refuses_a_non_numeric_type() {
        assert_eq!(of_type(&HirType::Bool), None);
        assert_eq!(of_type(&HirType::String), None);
    }
}
